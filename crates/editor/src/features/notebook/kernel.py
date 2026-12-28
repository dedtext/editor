# The editor's notebook kernel: one Python process that keeps a notebook's names between runs of its cells.
#
# Requests come in as lines of JSON on stdin, and replies go out as lines of JSON on the descriptor that was stdout
# when it started. Descriptors 1 and 2 are then pointed at a pipe that a thread forwards as `stream` messages, so that
# output from C and from subprocesses arrives in order with the rest. The cells read stdin from /dev/null.
#
# The messages take Jupyter's names:
#
#   - `execute_request` runs a cell's code, compiled at its line in the file under an entry of `linecache` of its own;
#   - `stream`, `execute_result`, `display_data` and `error` carry what it printed, showed, or failed with;
#   - a shown value's `data` is Jupyter's bundle of MIME types, from its `_repr_*_` methods, with its `metadata`;
#   - `execute_reply` ends it with its status and the time taken;
#   - `analyze_request` asks what each of some cells binds and reads, which `ast` and `symtable` answer without running;
#   - `inspect_request` asks for each name that the cells hold, with its type, a short value and its size, and with
#     the first rows of a table or else the first members of a collection or an object;
#   - `members_request` asks for the same of a member of a name, which a path of members' places in turn finds;
#   - `rows_request` asks for some rows of a table, by their place from 0;
#   - `slices_request` asks for the statistics of some slices of an array of more than two dimensions;
#   - a thread of its own answers `members_request`, `rows_request` and `slices_request`, so that a cell running does not hold them up;
#   - `forget_request` deletes names, and `reload_request` removes modules of the workspace from `sys.modules`;
#   - `store_request` pickles the names that a cell bound into a file of the cache, and an `execute_request` with a
#     `cache` loads them from it rather than running the cell, where it can.
#
# While a cell runs, an audit hook records each file that it opens to read outside Python's own folders, with its size
# and the time that it was modified, and each folder that it lists. A file opened to write, a socket or a database is
# an effect, which keeps the cell out of the cache.
#
# A SIGINT raises `KeyboardInterrupt` in the cell running, and is ignored between cells. An `interrupt_request` does
# the same where the editor cannot send a signal, as on Windows, so a thread reads the requests while a cell runs.
#
# pyplot draws inline, with the backend of matplotlib-inline where it and IPython are installed, and else with Agg. Each
# figure that a cell leaves open is shown as an image when the cell ends, and then closed, as Jupyter does. A backend
# that the environment already names is kept.

import ast, base64, builtins, codecs, collections, io, itertools, json, linecache, math, os, pickle, pprint, queue, re, reprlib, signal, stat, symtable
import sys, threading, time, tokenize, traceback, types

replies = os.fdopen(os.dup(1), "w", encoding="utf-8", errors="replace", newline="\n")
requests = os.fdopen(os.dup(0), "rb")
quiet_stdin = os.open(os.devnull, os.O_RDONLY)
os.dup2(quiet_stdin, 0)
os.close(quiet_stdin)
# The kernel keeps its own end of the pipe, which a cell that closes or moves descriptor 1 or 2 does not touch, and
# through which the mark that ends a cell's output always arrives.
pipe_read, capture = os.pipe()


def streams():
    # The output is read as UTF-8 with bare newlines, which Windows would otherwise write as its own code page and CRLF.
    def stream(fd):
        output = io.FileIO(fd, "w", closefd=False)
        return io.TextIOWrapper(output, "utf-8", "backslashreplace", "\n", line_buffering=True, write_through=True)
    sys.stdout, sys.stderr = stream(1), stream(2)


def recapture():
    # A cell may close descriptor 1 or 2 or point it elsewhere, which would lose what later cells print.
    # Windows gives a pipe and the null device the same identity, so there each descriptor is always pointed back.
    for fd in (1, 2):
        try:
            same = os.name != "nt" and os.path.sameopenfile(fd, capture)
        except OSError:
            same = False
        if not same:
            os.dup2(capture, fd)
    if sys.stdout is None or sys.stdout.closed or sys.stderr is None or sys.stderr.closed:
        streams()


# A failure as the kernel starts is told on the stderr that it started with, where the editor reads why a process ended.
startup_errors = os.fdopen(os.dup(2), "w", 1, encoding="utf-8", errors="backslashreplace")
sys.excepthook = lambda *error: traceback.print_exception(*error, file=startup_errors)
os.dup2(capture, 1)
os.dup2(capture, 2)
sys.stdin = io.TextIOWrapper(io.FileIO(0, "r", closefd=False))
streams()
lock = threading.Lock()
current = None
executing = False
drained = threading.Event()
MARK = b"\x00ded-drained\x00"
# The longest that a cell's end waits for what it printed, past which the forwarding thread is taken to have stopped.
DRAIN_SECONDS = 2.0


def send(msg_type, **content):
    line = json.dumps({"msg_type": msg_type, **content})
    with lock:
        replies.write(line + "\n")
        replies.flush()


def forward():
    decoder, pending = codecs.getincrementaldecoder("utf-8")("replace"), b""
    while True:
        chunk = os.read(pipe_read, 65536)
        if not chunk:
            return
        pending += chunk
        while True:
            at = pending.find(MARK)
            if at < 0:
                break
            text = decoder.decode(pending[:at])
            if text:
                send("stream", id=current, name="stdout", text=text)
            pending = pending[at + len(MARK):]
            drained.set()
        # The end of the bytes may be the start of a mark, which waits for the next chunk.
        keep = next((n for n in range(len(MARK) - 1, 0, -1) if pending.endswith(MARK[:n])), 0)
        text = decoder.decode(pending[:len(pending) - keep])
        pending = pending[len(pending) - keep:]
        if text:
            send("stream", id=current, name="stdout", text=text)


def drain():
    for stream in (sys.stdout, sys.stderr, sys.__stdout__, sys.__stderr__):
        try:
            stream.flush()
        except Exception:
            pass
    drained.clear()
    try:
        os.write(capture, MARK)
    except OSError:
        return
    drained.wait(DRAIN_SECONDS)


threading.Thread(target=forward, daemon=True).start()


def interrupted(signum, frame):
    if executing:
        raise KeyboardInterrupt


signal.signal(signal.SIGINT, interrupted)
inbox, lookups = queue.SimpleQueue(), queue.SimpleQueue()


def receive():
    for line in requests:
        try:
            kind = json.loads(line).get("msg_type")
        except (ValueError, AttributeError):
            kind = None
        if kind == "interrupt_request":
            # The signal's own handler wakes a wait such as `time.sleep`, which `_thread.interrupt_main` leaves asleep.
            signal.raise_signal(signal.SIGINT)
        elif kind in ("members_request", "rows_request", "slices_request"):
            lookups.put(line)
        else:
            inbox.put(line)
    inbox.put(b"")


threading.Thread(target=receive, daemon=True).start()
main = types.ModuleType("__main__")
main.__builtins__ = builtins
sys.modules["__main__"] = main
scope = main.__dict__


INLINE_BACKENDS = ("module://matplotlib_inline.backend_inline", "agg")


def default_backend():
    from importlib.util import find_spec
    try:
        inline = find_spec("matplotlib_inline") is not None and find_spec("IPython") is not None
    except (ImportError, ValueError):
        inline = False
    return INLINE_BACKENDS[0] if inline else "agg"


if not os.environ.get("MPLBACKEND"):
    os.environ["MPLBACKEND"] = default_backend()
# The `_repr_*_` methods that IPython's display reads after `_repr_mimebundle_`, each with the MIME type that it gives.
REPRS = [
    ("image/png", "_repr_png_"), ("image/jpeg", "_repr_jpeg_"), ("image/svg+xml", "_repr_svg_"),
    ("text/html", "_repr_html_"), ("text/markdown", "_repr_markdown_"), ("text/latex", "_repr_latex_"),
    ("application/json", "_repr_json_"), ("application/javascript", "_repr_javascript_"),
    ("application/pdf", "_repr_pdf_"),
]
# The MIME type of Jupyter's table schema, which the editor draws as a table.
TABLE_SCHEMA = "application/vnd.dataresource+json"
# The MIME types whose bytes Jupyter keeps in base64.
BINARY = {"image/png", "image/jpeg", "image/gif", "application/pdf"}
# The formats that a figure is drawn in, as `InlineBackend.figure_formats` names them, and the arguments of the drawing.
figure_formats = ["png"]
print_figure_kwargs = {"bbox_inches": "tight"}
# The ids of the figures that the cell running showed, which its end does not show again.
shown_figures = set()
# The lists that `%%capture` collects shown outputs into, the innermost last.
captures = []


def repr_method(value, name):
    """The method `name` of `value`, none for a class or for an object that answers every name, as IPython skips."""
    if isinstance(value, type):
        return None
    try:
        found = getattr(value, name, None)
        if found is not None and hasattr(value, "_ipython_canary_method_should_not_exist_"):
            return None
    except Exception:
        return None
    return found if callable(found) else None


def figure_data(figure, data, metadata):
    """Draws `figure` into `data` in each of `figure_formats`, as IPython's inline backend draws it."""
    if not figure.axes and not figure.lines:
        return
    if figure.canvas is None:
        from matplotlib.backend_bases import FigureCanvasBase
        FigureCanvasBase(figure)

    def drawn(form, dpi):
        buffer = io.BytesIO()
        figure.canvas.print_figure(buffer, **{"format": form, "facecolor": figure.get_facecolor(),
                                              "edgecolor": figure.get_edgecolor(), "dpi": dpi, **print_figure_kwargs})
        return buffer.getvalue()

    for form in figure_formats:
        if form in ("png", "retina", "png2x"):
            twice = form != "png"
            png = data["image/png"] = drawn("png", figure.dpi * (2 if twice else 1))
            if twice:
                width, height = int.from_bytes(png[16:20], "big"), int.from_bytes(png[20:24], "big")
                metadata["image/png"] = {"width": width // 2, "height": height // 2}
        elif form == "svg":
            data["image/svg+xml"] = drawn("svg", figure.dpi).decode("utf-8")
        elif form == "jpeg":
            data["image/jpeg"] = drawn("jpeg", figure.dpi)
        elif form == "pdf":
            data["application/pdf"] = drawn("pdf", figure.dpi)


def bundle(value, include=None, exclude=None):
    """The MIME bundle of `value` and its metadata, as IPython's display formats them."""
    data, metadata = {}, {}
    figures = sys.modules.get("matplotlib.figure")
    if figures is not None and isinstance(value, figures.Figure):
        shown_figures.add(id(value))
        figure_data(value, data, metadata)
    else:
        found = repr_method(value, "_repr_mimebundle_")
        if found is not None:
            try:
                result = found(include=include, exclude=exclude)
            except Exception as error:
                print(f"_repr_mimebundle_ of {type(value).__name__} failed: {error!r}", file=sys.stderr)
                result = None
            if isinstance(result, tuple) and len(result) == 2:
                result, more = result
                metadata.update(more or {})
            data.update(result if isinstance(result, dict) else {})
        for kind, name in REPRS:
            found = None if kind in data else repr_method(value, name)
            if found is None:
                continue
            try:
                result = found()
            except NotImplementedError:
                continue
            except Exception as error:
                print(f"{name} of {type(value).__name__} failed: {error!r}", file=sys.stderr)
                continue
            if isinstance(result, tuple) and len(result) == 2:
                result, metadata[kind] = result
            if result is not None:
                data[kind] = result
    pandas = sys.modules.get("pandas")
    if pandas is not None and TABLE_SCHEMA not in data and isinstance(value, pandas.DataFrame):
        try:
            data[TABLE_SCHEMA], metadata[TABLE_SCHEMA] = table_schema(value, pandas)
        except Exception:
            pass
    if "text/plain" not in data:
        data["text/plain"] = pprint.pformat(value, sort_dicts=False)
    return data, metadata


def table_schema(frame, pandas):
    """The table schema of the data frame `frame`, with the size of the whole frame and where rows are left out.

    A frame of more rows than `display.max_rows` is cut to its first and last rows, as pandas cuts its HTML. A frame of
    grouped columns gives the levels of each column's name.
    """
    rows, max_rows = len(frame), pandas.get_option("display.max_rows")
    metadata = {"rows": rows, "columns": len(frame.columns)}
    # The schema cannot hold grouped columns, so each column is named by its levels joined, and the levels go beside.
    if isinstance(frame.columns, pandas.MultiIndex):
        levels = [[str(part) for part in column] for column in frame.columns]
        frame = frame.set_axis([" / ".join(path) for path in levels], axis=1)
        metadata["column_levels"] = levels
    if max_rows is not None and rows > max_rows:
        half = max(1, (pandas.get_option("display.min_rows") or max_rows) // 2)
        frame = pandas.concat([frame.head(half), frame.tail(half)])
        metadata["gap"] = half
    return json.loads(frame.to_json(orient="table", date_format="iso", default_handler=str)), metadata


def encoded(data, include=None, exclude=None):
    """`data` as JSON keeps it, with bytes in base64 or decoded, and without the types that `include` and `exclude` drop.

    A type whose value JSON cannot encode is left out.
    """
    json_data = {}
    for kind, value in data.items():
        if include and kind not in include or exclude and kind in exclude:
            continue
        if isinstance(value, (bytes, bytearray)):
            value = base64.b64encode(value).decode() if kind in BINARY else bytes(value).decode(errors="replace")
        elif not isinstance(value, str) and not (kind == "application/json" or kind.endswith("+json")):
            value = str(value)
        try:
            json.dumps(value)
        except (TypeError, ValueError):
            continue
        json_data[kind] = value
    return json_data


def show(value, kind="execute_result", include=None, exclude=None, metadata=None, raw=False):
    """Sends `value` as an output, or collects it where `%%capture` collects outputs."""
    data, more = (dict(value), {}) if raw else bundle(value, include, exclude)
    more.update(metadata or {})
    data = encoded(data, include, exclude)
    if captures:
        captures[-1].append((data, more))
        return
    drain()
    send(kind, id=current, data=data, metadata=more)


class DisplayHandle:
    """What `display` gives for a `display_id`, whose update shows the value again after the outputs before it."""

    def __init__(self, display_id):
        self.display_id = display_id

    def display(self, value, **kwargs):
        display(value, **kwargs)

    def update(self, value, **kwargs):
        display(value, **kwargs)


def display(*values, include=None, exclude=None, metadata=None, raw=False, display_id=None, **kwargs):
    for value in values:
        show(value, "display_data", include, exclude, metadata, raw)
    if display_id:
        return DisplayHandle(display_id)
    return None


def backend():
    """The backend that matplotlib uses, in lowercase, read without choosing one where none is chosen yet."""
    matplotlib = sys.modules.get("matplotlib")
    params = getattr(matplotlib, "rcParams", None)
    name = dict.get(params, "backend") if isinstance(params, dict) else None
    return name.lower() if isinstance(name, str) else None


def flush_figures():
    """Shows each figure that pyplot has open and the cell did not show, then closes them all."""
    helpers, pyplot = sys.modules.get("matplotlib._pylab_helpers"), sys.modules.get("matplotlib.pyplot")
    if helpers is None or pyplot is None or backend() not in INLINE_BACKENDS:
        return
    try:
        for manager in helpers.Gcf.get_all_fig_managers():
            if id(manager.canvas.figure) not in shown_figures:
                display(manager.canvas.figure)
    finally:
        pyplot.close("all")


def inline_show(original):
    def show(*args, **kwargs):
        if backend() == "agg":
            return flush_figures()
        return original(*args, **kwargs)

    show.__wrapped__, show.ded_inline = original, True
    return show


builtins.display = display
imported = builtins.__import__


def routed(name, *args, **kwargs):
    """Imports as Python does, then puts the kernel's display in place of IPython's, and shows pyplot's figures inline.

    pyplot's `show` is replaced once pyplot has run, so that under Agg it shows the figures rather than warning.
    """
    module = imported(name, *args, **kwargs)
    modules = sys.modules
    for name in ("IPython", "IPython.display", "IPython.core.display_functions"):
        found = getattr(modules.get(name), "display", None)
        if callable(found) and found is not display:
            modules[name].display = display
    # IPython 9 removed its deprecated `set_matplotlib_formats`, which the kernel still gives.
    for name in ("IPython.display", "matplotlib_inline.backend_inline"):
        found = modules.get(name)
        if found is not None and getattr(found, "set_matplotlib_formats", None) is not magic_set_matplotlib_formats:
            found.set_matplotlib_formats = magic_set_matplotlib_formats
    pyplot = modules.get("matplotlib.pyplot")
    if pyplot is not None and not getattr(getattr(pyplot, "__spec__", None), "_initializing", False):
        found = getattr(pyplot, "show", None)
        if callable(found) and not getattr(found, "ded_inline", False):
            pyplot.show = inline_show(found)
    return module


builtins.__import__ = routed
SKIPPED = {tokenize.COMMENT, tokenize.NL, tokenize.NEWLINE, tokenize.INDENT, tokenize.DEDENT, tokenize.ENDMARKER}


def quiet(code):
    try:
        words = [t.string for t in tokenize.generate_tokens(io.StringIO(code).readline) if t.type not in SKIPPED]
    except (tokenize.TokenError, SyntaxError):
        return False
    return words[-1:] == [";"]


def failed(error, path, cell_names):
    """Sends `error` with its traceback cut to the frames of the notebook, each named by the notebook's path."""
    exception, parts, pending = traceback.TracebackException.from_exception(error), [], []
    pending.append(exception)
    while pending:
        part = pending.pop()
        if part is None or any(part is p for p in parts):
            continue
        parts.append(part)
        ours = [f.filename in cell_names for f in part.stack] + [True]
        frames = [f for f in part.stack[ours.index(True):] if f.filename != "<string>"]
        # A magic such as `%time` runs its code at the line of its call, which would show that line twice.
        frames = [f for f, after in zip(frames, frames[1:] + [None])
                  if not (after and f.filename in cell_names
                          and (after.filename, after.lineno) == (f.filename, f.lineno))]
        for frame in frames:
            if frame.filename in cell_names:
                frame.line
                frame.filename = path
        part.stack = traceback.StackSummary.from_list(frames)
        if getattr(part, "filename", None) in cell_names:
            part.filename = path
        pending += [part.__cause__, part.__context__]
    only = list(exception.format_exception_only())
    message = next((m for m in only if not m.startswith(" ")), only[-1])
    printed = list(exception.format())
    del printed[len(printed) - len(only) + only.index(message)]
    frames = [f for f in exception.stack if f.filename == path]
    located = isinstance(error, SyntaxError) and error.filename in cell_names and error.lineno
    line = frames[-1].lineno if frames else located or 0
    drain()
    send("error", id=current, ename=type(error).__name__, evalue=str(error),
         traceback="".join(printed), line=line, message=message.strip().replace("\n", " "))


cells_run = {}
PYTHON_PREFIXES = {os.path.realpath(p) for p in {sys.prefix, sys.base_prefix, sys.exec_prefix, sys.base_exec_prefix}}
watching = None
# The id of the thread that answers lookups, whose reads are not those of the cell.
lookup_thread = None


def python_own(path):
    real = os.path.realpath(path)
    return "__pycache__" in real or any(real == p or real.startswith(p + os.sep) for p in PYTHON_PREFIXES)


def stamped(path, into):
    if python_own(path):
        return
    found = os.stat(path)
    if stat.S_ISREG(found.st_mode):
        into["files"][os.path.abspath(path)] = [found.st_size, found.st_mtime_ns]


def audited(event, args):
    if watching is None or threading.get_ident() == lookup_thread:
        return
    try:
        if event == "open":
            path, mode, flags = args
            if not isinstance(path, (str, bytes, os.PathLike)):
                return
            path = os.fsdecode(path)
            if python_own(path):
                return
            writes = os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_TRUNC
            if mode and any(c in mode for c in "wax+") or not mode and flags and flags & writes:
                watching["effects"] = True
            else:
                stamped(path, watching)
        elif event in ("os.listdir", "os.scandir") and args and isinstance(args[0], (str, bytes, os.PathLike)):
            path = os.fsdecode(args[0])
            if not python_own(path):
                watching["folders"][os.path.abspath(path)] = [0, os.stat(path).st_mtime_ns]
        elif event.startswith("socket.") and event != "socket.getaddrinfo" or event == "sqlite3.connect":
            watching["effects"] = True
    except Exception:
        pass


sys.addaudithook(audited)


def constant_files(tree, into):
    """Stamps each file that a string constant of the cell names, which C code may open without an audit event."""
    for node in ast.walk(tree):
        if isinstance(node, ast.Constant) and isinstance(node.value, str) and 0 < len(node.value) < 1024:
            try:
                if "\n" not in node.value and os.path.isfile(node.value):
                    stamped(node.value, into)
            except (OSError, ValueError):
                pass


def loaded(request):
    """Loads the names that a cell bound from its file in the cache, and whether that worked."""
    try:
        with open(request["cache"], "rb") as file:
            values = pickle.load(file)
        for name, module in values.pop("__modules__", {}).items():
            values[name] = __import__(module, fromlist=["_"])
        scope.update(values)
        os.utime(request["cache"])
        return True
    except Exception:
        return False


def store(request):
    """Pickles the names that a cell bound into a file of the cache, with a module by its name."""
    values, modules = {}, {}
    for name in request["names"]:
        if name not in scope:
            return send("store_reply", id=request["id"], ok=False)
        value = scope[name]
        if isinstance(value, types.ModuleType):
            modules[name] = value.__name__
        else:
            values[name] = value
    values["__modules__"] = modules
    partial = request["file"] + ".partial"
    try:
        os.makedirs(os.path.dirname(partial), exist_ok=True)
        with open(partial, "wb") as file:
            pickle.dump(values, file, protocol=pickle.HIGHEST_PROTOCOL)
        os.replace(partial, request["file"])
        send("store_reply", id=request["id"], ok=True)
    except Exception:
        try:
            os.remove(partial)
        except OSError:
            pass
        send("store_reply", id=request["id"], ok=False)


def reload(paths):
    """Removes each module of the workspace from `sys.modules`, so that the next import reads its source again."""
    for name, module in list(sys.modules.items()):
        found = getattr(module, "__file__", None)
        if name != "__main__" and found and not python_own(found):
            sys.modules.pop(name, None)


def execute(request):
    global current, executing, running_file
    current, path, count = request["id"], request["path"], request["count"]
    padded = "\n" * request["line"] + request["code"]
    cell_name = running_file = f"<cell {count} of {path}>"
    shown_figures.clear()
    cells_run[cell_name] = True
    linecache.cache[cell_name] = (len(padded), None, padded.splitlines(True), cell_name)
    scope.setdefault("__file__", path)
    started, status = time.perf_counter(), "ok"
    global watching
    if request.get("cache") and loaded(request):
        send("execute_reply", id=current, status=status, execution_count=count, cached=True,
             elapsed=time.perf_counter() - started, files=[], folders=[], effects=False)
        current = None
        return
    watching = {"files": {}, "folders": {}, "effects": False}
    try:
        executing = True
        tree = ast.parse(magic_translate(padded), cell_name)
        constant_files(tree, watching)
        last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
        exec(compile(tree, cell_name, "exec"), scope)
        if last is not None:
            value = eval(compile(ast.Expression(last.value), cell_name, "eval"), scope)
            if value is not None and not quiet(request["code"]):
                scope["_"] = value
                show(value)
        executing = False
    except KeyboardInterrupt as error:
        executing, status = False, "aborted"
        failed(error, path, cells_run)
    except BaseException as error:
        executing, status = False, "error"
        failed(error, path, cells_run)
    # The figures that a cell drew show even where it failed, as Jupyter shows them.
    try:
        flush_figures()
    except Exception as error:
        status = "error" if status == "ok" else status
        failed(error, path, cells_run)
    elapsed = time.perf_counter() - started
    read, watching = watching, None
    recapture()
    drain()
    files = [[path, *stamp] for path, stamp in read["files"].items()]
    folders = [[path, *stamp] for path, stamp in read["folders"].items()]
    send("execute_reply", id=current, status=status, execution_count=count, elapsed=elapsed, cached=False,
         files=files, folders=folders, effects=read["effects"])
    current = None


def root(node):
    while isinstance(node, (ast.Attribute, ast.Subscript, ast.Starred)):
        node = node.value
    return node.id if isinstance(node, ast.Name) else None


DYNAMIC = {"exec", "eval", "globals", "locals", "vars"}


def analyze(code):
    """What a cell binds, changes through a name, imports and reads, and whether it may read any name."""
    try:
        code = magic_translate(code, analysis=True)
        tree = ast.parse(code)
        table = symtable.symtable(code, "<cell>", "exec")
    except (SyntaxError, ValueError, UsageError):
        return {"binds": [], "mutates": [], "imports": [], "reads": [], "dynamic": False, "pure": False, "error": True}
    binds, mutates, imports, first_bind, first_load = set(), set(), set(), {}, {}
    state = {"dynamic": False, "pure": True}

    def bound(name, k):
        binds.add(name)
        first_bind.setdefault(name, k)

    def target(node, k):
        if isinstance(node, ast.Name):
            bound(node.id, k)
        elif isinstance(node, (ast.Tuple, ast.List)):
            for element in node.elts:
                target(element, k)
        elif isinstance(node, ast.Starred):
            target(node.value, k)
        elif root(node):
            mutates.add(root(node))
            state["pure"] = False

    def statements(body, k, top):
        for statement in body:
            if isinstance(statement, (ast.Assign, ast.AnnAssign, ast.AugAssign)):
                if isinstance(statement, ast.AugAssign) and isinstance(statement.target, ast.Name):
                    first_load.setdefault(statement.target.id, k)
                    state["pure"] = False
                for node in statement.targets if isinstance(statement, ast.Assign) else [statement.target]:
                    target(node, k)
            elif isinstance(statement, (ast.Import, ast.ImportFrom)):
                for alias in statement.names:
                    if alias.name == "*":
                        state["dynamic"] = True
                        state["pure"] = False
                    else:
                        imports.add(alias.asname or alias.name.split(".")[0])
            elif isinstance(statement, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                bound(statement.name, k)
            elif isinstance(statement, ast.Delete):
                state["pure"] = False
                for node in statement.targets:
                    target(node, k)
            elif isinstance(statement, ast.Expr):
                call = statement.value
                if isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute) and root(call.func.value):
                    mutates.add(root(call.func.value))
                if not (top and statement is tree.body[-1]):
                    state["pure"] = False
            else:
                state["pure"] = False
                if isinstance(statement, (ast.For, ast.AsyncFor)):
                    target(statement.target, k)
                if isinstance(statement, (ast.With, ast.AsyncWith)):
                    for item in statement.items:
                        if item.optional_vars is not None:
                            target(item.optional_vars, k)
                if isinstance(statement, ast.Try) or type(statement).__name__ == "TryStar":
                    for handler in statement.handlers:
                        if handler.name:
                            bound(handler.name, k)
                for field in ("body", "orelse", "finalbody", "handlers"):
                    inner = getattr(statement, field, [])
                    statements([s for s in inner if isinstance(s, ast.stmt)], k, False)
                    for handler in (s for s in inner if isinstance(s, ast.ExceptHandler)):
                        statements(handler.body, k, False)
                for case in getattr(statement, "cases", []):
                    statements(case.body, k, False)

    for k, statement in enumerate(tree.body):
        for node in ast.walk(statement):
            if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load):
                first_load.setdefault(node.id, k)
                if node.id in DYNAMIC:
                    state["dynamic"] = True
            elif type(node).__name__ == "NamedExpr" and isinstance(node.target, ast.Name):
                bound(node.target.id, k)
            elif isinstance(node, (ast.Global, ast.Nonlocal)):
                state["pure"] = False
        statements([statement], k, True)
    referenced = set()

    def visit(table, top):
        for symbol in table.get_symbols():
            if symbol.is_referenced() and (top or symbol.is_global()):
                referenced.add(symbol.get_name())
        for child in table.get_children():
            visit(child, False)

    visit(table, True)
    first_load.pop("_ded_magic", None)
    mutates.discard("_ded_magic")
    reads = [n for n in first_load if n in referenced and not first_bind.get(n, len(tree.body)) < first_load[n]]
    reads += [n for n in sorted(mutates - binds) if n not in reads]
    return {
        "binds": sorted(binds),
        "mutates": sorted(mutates - binds),
        "imports": sorted(imports),
        "reads": reads,
        "dynamic": state["dynamic"],
        "pure": state["pure"] and not mutates,
    }


# The default repr of an object, such as `<__main__.Curve object at 0x10f3>`, whose path is in the first group.
ADDRESSED = re.compile(r"<([\w.]+) object at 0x[0-9a-fA-F]+>")


def public(path):
    """The path `path` of a class without `__main__` and without each private module, such as `scipy.stats.norm_gen`."""
    *modules, name = path.split(".")
    return ".".join([m for m in modules if not m.startswith("_")] + [name])


class Short(reprlib.Repr):
    def repr_instance(self, x, level):
        if type(x).__module__ == "numpy" and getattr(x, "shape", None) == () and hasattr(x, "item"):
            return self.repr1(x.item(), level)
        text = ADDRESSED.sub(lambda found: f"<{public(found[1])}>", builtins.repr(x)).replace("__main__.", "")
        if len(text) > self.maxother:
            half = max(0, (self.maxother - 3) // 2)
            return text[:half] + "..." + text[len(text) - (self.maxother - 3 - half):]
        return text


short = Short()
short.maxstring, short.maxother = 60, 60
# The rows of a table and the members of a value that a reply holds, past which it counts those that it leaves out.
SAMPLED_ROWS, CHILDREN = 5, 50
# The first items of a list of plain values that a reply holds.
SAMPLED_ITEMS = 20
# The first items of a list that decide whether it is a table of records and what its columns are, and the most
# columns that such a table may have.
READ_RECORDS, MOST_FIELDS = 1000, 256
# The types of the items of a list that is a table of one column.
PLAIN = (str, bytes, int, float, complex, bool)
# The collections whose type is written with the one type of their items, such as `list[int]`.
HOMOGENEOUS = (list, set, frozenset, collections.deque)
# The longest name of the type of the items that a collection's type is written with.
ITEM_NAME = 16
# The values that have no members to list.
ATOMS = (str, bytes, bytearray, int, float, complex, bool, type(None), types.ModuleType, type, range)


def thousands(n):
    return f"{n:,}"


def brief(value):
    try:
        return short.repr(value)
    except Exception:
        return "…"


def size(value):
    """The size of `value` that its type does not say, such as a frame's rows and columns, or a module's version."""
    try:
        if isinstance(value, types.ModuleType):
            version = getattr(value, "__version__", None)
            return version if isinstance(version, str) else ""
        shape = getattr(value, "shape", None)
        if isinstance(shape, tuple) and shape and all(isinstance(n, int) for n in shape) and not isinstance(value, type):
            return " × ".join(map(thousands, shape))
        if isinstance(value, (list, tuple, set, frozenset, dict)):
            return thousands(len(value)) + (" item" if len(value) == 1 else " items")
    except Exception:
        pass
    return ""


def cell(value):
    text = value if isinstance(value, str) else brief(value)
    return text if len(text) <= 60 else text[:59] + "…"


def columns_of(value, shape):
    if len(shape) > 2:
        return [str(k) for k in range(shape[-1])]
    if len(shape) == 1:
        name = getattr(value, "name", None)
        return [str(name) if isinstance(name, (str, int)) and name != "" else "0"]
    found = getattr(value, "columns", None)
    return [str(c) for c in found] if found is not None else [str(k) for k in range(shape[1])]


def labeled(part, shape, start=0):
    """The label and the cells of each row of `part`, a slice from `start` of a table of the shape `shape`.

    A table of one dimension, such as a series or a vector, has one cell in each row.
    """
    if len(shape) == 1:
        if hasattr(part, "items") and hasattr(part, "index"):
            found = [(cell(label), (item,)) for label, item in part.items()]
        else:
            found = [(at, (item,)) for at, item in enumerate(part.tolist() if hasattr(part, "tolist") else part, start)]
    elif hasattr(part, "itertuples"):
        found = [(cell(row[0]), row[1:]) for row in part.itertuples(index=True, name=None)]
    else:
        found = list(enumerate(part.rows() if hasattr(part, "rows") else part.tolist(), start))
    return [{"label": str(label), "cells": [cell(c) for c in row]} for label, row in found]


def table_shape(value):
    """The shape of `value` where it is a table of one or more dimensions."""
    shape = getattr(value, "shape", None)
    if isinstance(value, type) or not (isinstance(shape, tuple) and shape):
        return None
    if len(shape) > 2 and not (hasattr(value, "tolist") and all(isinstance(n, int) for n in shape)):
        return None
    return shape


def stacked(value, shape, start, count):
    """The rows from `start` of an array of more than two dimensions, whose last axis is the columns.

    A row is labeled by its place along each of the other axes, such as `12, 345`.
    """
    total, rows = math.prod(shape[:-1]), []
    for at in range(start, min(start + count, total)):
        place = []
        for n in reversed(shape[:-1]):
            at, k = divmod(at, n)
            place.append(k)
        place = tuple(reversed(place))
        rows.append({"label": ", ".join(map(str, place)), "cells": [cell(c) for c in value[place].tolist()]})
    widest = ", ".join(str(max(n - 1, 0)) for n in shape[:-1])
    return {"columns": columns_of(value, shape), "rows": rows, "total": total, "widest": widest}


def fields(item):
    """The names and values of the fields of a record, which is a dict, a named tuple or a data class's instance."""
    if isinstance(item, dict):
        return ((key if isinstance(key, str) else brief(key), field) for key, field in item.items())
    if isinstance(item, tuple) and hasattr(item, "_fields"):
        return zip(item._fields, item)
    if hasattr(type(item), "__dataclass_fields__") and not isinstance(item, type):
        return ((f.name, getattr(item, f.name)) for f in sys.modules["dataclasses"].fields(item))
    return None


def record_columns(value):
    """The columns of a list of records in the order that their fields are first seen, or none for any other value.

    Each of the list's first items must be a record, and the records must share most of their fields.
    """
    if not isinstance(value, (list, tuple)) or not value or hasattr(value, "_fields"):
        return None
    columns, widest = {}, 0
    for item in value[:READ_RECORDS]:
        found = fields(item)
        if found is None:
            return None
        count = 0
        for name, _ in found:
            columns.setdefault(name)
            count += 1
        widest = max(widest, count)
    if widest == 0 or len(columns) > min(2 * widest, MOST_FIELDS):
        return None
    return list(columns)


def records(value, start, count):
    """The rows of a list of records from `start`, or none for any other value.

    A field that a record lacks has an empty cell, as does every field of an item past the first that is not a record.
    """
    columns = record_columns(value)
    if columns is None:
        return None
    rows = []
    for at, item in enumerate(value[start:start + count], start):
        found = dict(fields(item) or ())
        rows.append({"label": str(at), "cells": [cell(found[c]) if c in found else "" for c in columns]})
    return {"columns": columns, "rows": rows, "total": len(value)}


def plain_type(value):
    """The name of the one type of the items of a list of plain values, such as `str`, or none for any other value."""
    if not isinstance(value, (list, tuple)) or not value or hasattr(value, "_fields"):
        return None
    kinds = {type(item) for item in value[:READ_RECORDS]}
    kind = kinds.pop()
    # A scalar of numpy, such as a `float64`, has a shape without dimensions.
    plain = kind in PLAIN or getattr(value[0], "shape", None) == () and hasattr(value[0], "item")
    return kind.__name__ if plain and not kinds else None


def plain_rows(value, start, count):
    """The rows of a list of plain values from `start`, one item in each, or none for any other value."""
    kind = plain_type(value)
    if kind is None:
        return None
    rows = [{"label": str(at), "cells": [cell(brief(item))]} for at, item in enumerate(value[start:start + count], start)]
    return {"columns": [kind], "rows": rows, "total": len(value), "items": True}


def sampled(value):
    """The first rows of a table, with its columns' names and each row's label.

    A table is a data frame, a series, an array, a list of records or a list of plain values of one type.
    """
    shape = table_shape(value)
    if shape is None:
        try:
            return plain_rows(value, 0, SAMPLED_ITEMS) or records(value, 0, SAMPLED_ROWS)
        except Exception:
            return None
    try:
        if len(shape) > 2:
            return stacked(value, shape, 0, SAMPLED_ROWS)
        head = value.head(SAMPLED_ROWS) if hasattr(value, "head") else value[:SAMPLED_ROWS]
        return {"columns": columns_of(value, shape), "rows": labeled(head, shape), "total": int(shape[0])}
    except Exception:
        return None


def rows_of(value, start, count):
    """The rows of the table `value` from `start`, or none where `value` is not a table."""
    shape = table_shape(value)
    if shape is None:
        try:
            return plain_rows(value, start, count) or records(value, start, count)
        except Exception:
            return None
    try:
        if len(shape) > 2:
            return stacked(value, shape, start, count)
        part = value.iloc[start:start + count] if hasattr(value, "iloc") else value[start:start + count]
        return {"columns": columns_of(value, shape), "rows": labeled(part, shape, start), "total": int(shape[0])}
    except Exception:
        return None


# The most bands that an array's slices are gathered in, the most values that their statistics read and the values that
# one reply reads, so that a request for rows waits on no more than those.
MOST_BANDS, MOST_READ, READ_AT_ONCE = 2000, 1 << 26, 1 << 21


def band_of(np, part, rows, first, step):
    """The statistics of the slices `part` of an array, the first of them at `first`, or none where it has no numbers.

    `part` has each `step`th place of the array's second axis, and `rows` is the array's shape without its last axis.
    A place is given as its row and column in the table.
    """
    if hasattr(part, "detach"):
        part = part.detach().cpu()
        part = part.double() if part.is_floating_point() else part
    part = np.asarray(part)
    if part.dtype.kind not in "biuf":
        return None
    part = part.astype("float64")
    finite = np.isfinite(part)

    def place(at):
        *place, column = map(int, np.unravel_index(int(at), part.shape))
        place[0], place[1:2] = place[0] + first, [k * step for k in place[1:2]]
        row = 0
        for k, n in zip(place, rows):
            row = row * n + k
        return [row, column]

    numerals = part[finite]
    numbers = [float(n) for n in (numerals.min(), numerals.mean(), numerals.max(), numerals.std())] if numerals.size else []
    return {"numbers": numbers if all(map(math.isfinite, numbers)) else [], "nans": int(np.isnan(part).sum()), "infinities": int(np.isinf(part).sum()),
            "hole": place(finite.argmin()) if numerals.size < part.size else None,
            "low": place(np.where(finite, part, np.inf).argmin()),
            "high": place(np.where(finite, part, -np.inf).argmax())}


def slices_of(value, start):
    """The statistics of the bands of slices of `value` from the band `start`, or none where it is not such an array.

    A reply has as many bands as it can read at once, and at least one.
    """
    np, shape = sys.modules.get("numpy"), table_shape(value)
    if np is None or shape is None or len(shape) < 3 or not all(shape):
        return None
    each, total = -(-shape[0] // MOST_BANDS), math.prod(shape)
    step = min(-(-total // MOST_READ), shape[1])
    bands, count = [], max(1, READ_AT_ONCE * step * shape[0] // (total * each))
    with np.errstate(all="ignore"):
        for first in range(start * each, min((start + count) * each, shape[0]), each):
            band = band_of(np, value[first:first + each, ::step], shape[:-1], first, step)
            if band is None:
                return None
            bands.append(band)
    return {"bands": bands, "each": each, "step": step, "shape": list(shape)}


def members(value):
    """The items of a collection or the attributes of an object, as pairs of a name and a value.

    An array of more than two dimensions has the slices along its first axis as items.
    """
    if isinstance(value, ATOMS) or callable(value):
        return None
    if isinstance(value, dict):
        return ((brief(key), item) for key, item in value.items())
    if isinstance(value, (list, tuple)):
        return ((str(k), item) for k, item in enumerate(value))
    if isinstance(value, (set, frozenset)):
        return ((str(k), item) for k, item in enumerate(value))
    shape = getattr(value, "shape", None)
    if isinstance(shape, tuple) and len(shape) > 2 and all(isinstance(n, int) for n in shape):
        return ((str(k), value[k]) for k in range(shape[0]))
    attributes = getattr(value, "__dict__", None)
    if isinstance(attributes, dict):
        return ((name, item) for name, item in attributes.items() if not name.startswith("_"))
    return None


def opens(value):
    """Whether `value` is a table or has a member."""
    try:
        if table_shape(value) is not None:
            return True
        found = members(value)
        return found is not None and next(iter(found), None) is not None
    except Exception:
        return False


def item_type(value):
    """The name of the one type of the items of a list, a set or a deque.

    The name is empty where the items differ in type or the collection is empty, or where it is longer than `ITEM_NAME`.
    """
    try:
        if not isinstance(value, HOMOGENEOUS) or not value:
            return ""
        kinds = {type(item) for item in itertools.islice(value, READ_RECORDS)}
        name = kinds.pop().__name__
        return name if not kinds and len(name) <= ITEM_NAME else ""
    except Exception:
        return ""


def described(name, value):
    return {"name": name, "type": type(value).__name__, "item": item_type(value), "value": brief(value),
            "size": size(value), "opens": opens(value)}


def member(name, path):
    """The value that `path` finds from the name `name` through the place of a member at each step."""
    value = scope[name]
    for place in path:
        found = members(value)
        if found is None:
            raise LookupError(place)
        for at, (_, item) in enumerate(found):
            if at == place:
                value = item
                break
        else:
            raise LookupError(place)
    return value


def inspected(name, value):
    variable = described(name, value)
    sample = sampled(value)
    if sample is not None:
        variable["sample"] = sample
        return variable
    try:
        found = members(value)
        if found is not None:
            children, more = [], 0
            for key, item in found:
                if len(children) < CHILDREN:
                    children.append(described(key, item))
                else:
                    more += 1
            variable["children"], variable["more"] = children, more
    except Exception:
        pass
    return variable


# The kinds of value that an import or a definition binds, rather than data.
DEFINITIONS = (types.ModuleType, type, types.FunctionType, types.BuiltinFunctionType, types.MethodType,
               # Python 3.8 has neither of these types, and Python 3.9 has only the first.
               *(getattr(types, name) for name in ("GenericAlias", "UnionType") if hasattr(types, name)))


def definition(value):
    """Whether `value` is code rather than data, such as a module, a function, a class or a type hint."""
    return isinstance(value, DEFINITIONS) or type(value).__module__ in ("typing", "typing_extensions")


def inspect():
    names = []
    for name, value in list(scope.items()):
        if name.startswith("__") or isinstance(value, types.ModuleType) and name == "__builtins__":
            continue
        variable = inspected(name, value)
        variable["definition"] = definition(value)
        names.append(variable)
    return names


def look_up():
    """Answers each request for a member or for rows, also while a cell runs."""
    global lookup_thread
    lookup_thread = threading.get_ident()
    while True:
        request = json.loads(lookups.get())
        name = request["name"]
        if request["msg_type"] == "members_request":
            try:
                found = inspected(name, member(name, request["path"]))
            except Exception:
                found = None
            send("members_reply", name=name, path=request["path"], found=found)
        elif request["msg_type"] == "slices_request":
            try:
                found = slices_of(scope[name], request["start"])
            except Exception:
                found = None
            send("slices_reply", id=request["id"], found=found)
        else:
            try:
                found = rows_of(scope[name], request["start"], request["count"])
            except Exception:
                found = None
            send("rows_reply", id=request["id"], found=found)


threading.Thread(target=look_up, daemon=True).start()
sys.excepthook = sys.__excepthook__
startup_errors.close()
send("hello", python=".".join(map(str, sys.version_info[:3])))
while True:
    request = {}
    try:
        line = inbox.get()
        if not line:
            break

        request = json.loads(line)
        kind = request["msg_type"]
        if kind == "execute_request":
            execute(request)
        elif kind == "analyze_request":
            send("analyze_reply", cells={key: analyze(code) for key, code in request["cells"].items()})
        elif kind == "inspect_request":
            send("inspect_reply", names=inspect())
        elif kind == "forget_request":
            for name in request["names"]:
                scope.pop(name, None)
            send("forget_reply", names=request["names"])
        elif kind == "reload_request":
            reload(request["paths"])
            send("reload_reply", paths=request["paths"])
        elif kind == "store_request":
            store(request)
    except KeyboardInterrupt:
        continue
    except Exception as error:
        # A request that fails ends its cell rather than the kernel, and a cell's end is always sent.
        if request.get("msg_type") == "execute_request":
            send("error", id=request.get("id"), ename=type(error).__name__, evalue=str(error),
                 traceback=traceback.format_exc(), message=f"The kernel failed: {error}")
            send("execute_reply", id=request.get("id"), status="error", execution_count=request.get("count"),
                 elapsed=0.0, cached=False, files=[], folders=[], effects=True)
        current = None
