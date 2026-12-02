# IPython's magics and shell escapes in a notebook's cells, which the kernel rewrites as calls before it parses a cell.
#
# A cell that parses as Python is left as it is. In one that does not, each line that starts a statement with `%`,
# `%%` or `!` becomes a call to `_ded_magic` on the same line, so that each line of the cell stays the same line:
#
#   - `%name args` and `targets = %name args` call `_ded_magic.line`;
#   - `%%name args` on the cell's first line calls `_ded_magic.cell` with the rest of the cell;
#   - `!command`, `!!command` and `targets = !command` call `_ded_magic.shell`.
#
# A line that starts with the name of a line magic and does not parse alone, such as `pip install numpy`, is that magic,
# as IPython's automagic takes it.
#
# A magic that only a frontend acts on, such as `%autosave`, does nothing. One that is deprecated runs as what replaced
# it, so `%pylab` runs as `%matplotlib inline` with its imports and `%%file` runs as `%%writefile`.
#
# The analysis of a cell takes `%time`, `%timeit`, `%prun` and the cell magics of the same names as the code that they
# run, so that the names that the code reads and binds are found.

import ast, builtins, io, os, re, shlex, subprocess, sys, time, tokenize, types


class UsageError(Exception):
    """The error of a magic that is unknown, unsupported or given wrong arguments, under IPython's class name."""


UsageError.__module__ = "builtins"
MAGIC_LINE = re.compile(r"(?P<indent>[ \t]*)(?:(?P<targets>[A-Za-z_][\w\s,.\[\]]*?)\s*=(?!=)\s*)?"
                        r"(?P<escape>%%|%|!!|!)(?P<rest>.*)")
AUTOMAGIC_LINE = re.compile(r"(?P<indent>[ \t]*)(?P<name>[A-Za-z_]\w*)(?P<rest>(?:[ \t].*)?)")
# The magics whose arguments are Python code, which the analysis of a cell reads as code.
PYTHON_MAGICS = {"time", "timeit", "prun", "capture"}
# The options of each magic that takes a value, as `getopt` spells them.
OPTION_VALUES = {"timeit": "n:r:p:", "prun": "s:l:T:D:", "run": "m:"}
# The extensions whose work the editor already does or does not need, which `%load_ext` takes quietly.
QUIET_EXTENSIONS = {"autoreload", "dotenv", "storemagic"}
# The magics of IPython that only a frontend or a terminal acts on, which do nothing here.
IGNORED = {
    "aimport", "alias", "alias_magic", "autoawait", "autocall", "automagic", "autoreload", "autosave", "clear",
    "colors", "doctest_mode", "gui", "killbgscripts", "pdb", "pprint", "precision", "rehashx", "unalias", "xmode",
}
# The magics of IPython that need its terminal, its history or its pager, which fail with a reason.
UNSUPPORTED = {
    "bookmark", "connect_info", "debug", "dhist", "dirs", "ed", "edit", "hist", "history", "load", "loadpy",
    "logoff", "logon", "logstart", "logstate", "logstop", "macro", "notebook", "page", "pdef", "pdoc", "pfile",
    "pinfo", "pinfo2", "popd", "psearch", "psource", "pushd", "qtconsole", "recall", "rerun", "save", "store", "tb",
}
SHELL_ALIASES = {"cat": "cat", "cp": "cp", "ll": "ls -F -l", "ls": "ls -F", "mkdir": "mkdir", "mv": "mv", "rm": "rm",
                 "rmdir": "rmdir"}
SCRIPTS = {"bash": ["bash"], "sh": ["sh"], "zsh": ["zsh"], "perl": ["perl"], "ruby": ["ruby"], "pypy": ["pypy"],
           "python": [sys.executable], "python3": [sys.executable], "script": []}
SHOWN_AS = {"html": "text/html", "HTML": "text/html", "markdown": "text/markdown", "latex": "text/latex",
            "svg": "image/svg+xml", "javascript": "application/javascript", "js": "application/javascript"}
FIGURE_FORMATS = {"png", "retina", "png2x", "svg", "jpeg", "jpg", "pdf"}
# The file name that the cell running is compiled under, which the kernel sets before each cell.
running_file = "<cell>"
previous_folder = None


def magic_continues(text):
    """Whether the end of `text` is inside a string, a bracket or a continued line, where a line is not a statement."""
    try:
        for _ in tokenize.generate_tokens(io.StringIO(text + "\n").readline):
            pass
    except (tokenize.TokenError, SyntaxError):
        return True
    return False


def magic_parses(text):
    try:
        ast.parse(text)
        return True
    except (SyntaxError, ValueError):
        return False


def magic_options(args, values, name, long_values=()):
    """The options at the start of `args`, by their letter or long name, and the text after them.

    A letter in `values` before a `:`, and a long name in `long_values`, takes the word after it. The text after the
    options keeps its spacing and quotes.
    """
    options, rest = {}, args.lstrip()
    while True:
        word, _, after = rest.partition(" ")
        if not word.startswith("-") or word == "-":
            return options, rest
        rest = after.lstrip()
        if word == "--":
            return options, rest
        if word.startswith("--"):
            key, equals, value = word[2:].partition("=")
            if key in long_values and not equals:
                value, _, rest = rest.partition(" ")
                rest = rest.lstrip()
            if key in long_values and not value:
                raise UsageError(f"Option --{key} of %{name} needs a value.")
            options[key] = value if key in long_values else True
            continue
        letters = word[1:]
        for k, letter in enumerate(letters):
            if letter + ":" not in values:
                options[letter] = True
                continue
            value = letters[k + 1:]
            if not value:
                value, _, rest = rest.partition(" ")
                rest = rest.lstrip()
            if not value:
                raise UsageError(f"Option -{letter} of %{name} needs a value.")
            options.setdefault(letter, []).append(value)
            break


def magic_line(line, analysis):
    """The Python of the line `line` of a cell where it is a magic, a shell escape or an automagic, none where not."""
    found = MAGIC_LINE.fullmatch(line)
    if found:
        indent, targets, escape, rest = found.group("indent", "targets", "escape", "rest")
        assign = f"{targets.strip()} = " if targets else ""
        if escape.startswith("!"):
            return f"{indent}{assign}_ded_magic.shell({rest.strip()!r}, {bool(targets) or escape == '!!'})"
        name, _, args = rest.strip().partition(" ")
        if escape == "%%":
            name = "%" + name
    else:
        found = AUTOMAGIC_LINE.fullmatch(line)
        if not found or not magic_known(found.group("name")) or magic_parses(line.strip()):
            return None
        indent, assign, name, args = found.group("indent"), "", found.group("name"), found.group("rest")
    args = args.strip()
    if analysis and name in PYTHON_MAGICS - {"capture"}:
        options, code = magic_options(args, OPTION_VALUES.get(name, ""), name)
        return f"{indent}_ded_magic(); {assign}{code or 'pass'}"
    return f"{indent}{assign}_ded_magic.line({name!r}, {args!r})"


def magic_translate(code, analysis=False):
    """The Python of the cell `code`, with each magic and shell escape as a call on its line.

    For the analysis of a cell, a magic that runs Python is that Python.
    """
    if magic_parses(code):
        return code
    lines = code.split("\n")
    first = next((k for k, line in enumerate(lines) if line.strip()), None)
    if first is not None and lines[first].startswith("%%"):
        name, _, args = lines[first][2:].strip().partition(" ")
        body = "\n".join(lines[first + 1:])
        if analysis and name in PYTHON_MAGICS:
            options, rest = magic_options(args, OPTION_VALUES.get(name, ""), name)
            target = rest.split()[0] if name == "capture" and rest.split() else None
            head = "_ded_magic()" + (f"; {target} = None" if target and target.isidentifier() else "")
            return "\n".join(lines[:first] + [head]) + "\n" + magic_translate(body, analysis)
        call = f"_ded_magic.cell({name!r}, {args.strip()!r}, {body!r}, {first + 1})"
        return "\n".join(lines[:first] + [call] + [""] * (len(lines) - first - 1))
    out = []
    for line in lines:
        translated = magic_line(line, analysis)
        if translated is not None and not magic_continues("\n".join(out)):
            line = translated
        out.append(line)
    return "\n".join(out)


def magic_known(name):
    return name in LINE_MAGICS or name in IGNORED or name in SHELL_ALIASES


def magic_namespace(frame):
    return frame.f_globals if frame.f_locals is frame.f_globals else {**frame.f_globals, **frame.f_locals}


def magic_expand(text, frame):
    """`text` with each `{expression}` and `$name` replaced by its value in `frame`, as IPython expands a magic's line.

    An expression that fails stays as it was, and `$$` is a `$`.
    """
    names = magic_namespace(frame)

    def braces(found):
        try:
            return str(eval(found.group(1), names))
        except Exception:
            return found.group(0)

    def dollar(found):
        if found.group(0) == "$$":
            return "$"
        return str(names[found.group(1)]) if found.group(1) in names else found.group(0)

    text = re.sub(r"(?<!\{)\{([^{}]+)\}(?!\})", braces, text)
    return re.sub(r"\$\$|\$([A-Za-z_]\w*)", dollar, text)


def magic_python(code, line, frame, returns=True):
    """Runs `code` from line `line` of the cell in the names of `frame`, and gives the value of its last expression."""
    tree = ast.parse("\n" * line + magic_translate(code), running_file)
    last = tree.body.pop() if returns and tree.body and isinstance(tree.body[-1], ast.Expr) else None
    names, local = frame.f_globals, frame.f_locals
    exec(compile(tree, running_file, "exec"), names, local)
    if last is not None:
        return eval(compile(ast.Expression(last.value), running_file, "eval"), names, local)
    return None


def magic_duration(seconds, precision=3):
    """`seconds` in IPython's words, such as `1.23 ms` or `2min 5s`."""
    if seconds >= 60.0:
        parts, left = [], seconds
        for suffix, length in (("d", 86400), ("h", 3600), ("min", 60), ("s", 1)):
            value = int(left // length)
            if value > 0:
                left %= length
                parts.append(f"{value}{suffix}")
            if left < 1:
                break
        return " ".join(parts)
    units, scales = ["s", "ms", "µs", "ns"], [1, 1e3, 1e6, 1e9]
    import math
    order = min(-int(math.floor(math.log10(seconds)) // 3), 3) if seconds > 0.0 else 3
    return "%.*g %s" % (precision, seconds * scales[order], units[order])


def magic_time(code, line, frame):
    started, before = time.perf_counter(), os.times()
    try:
        return magic_python(code, line, frame)
    finally:
        after, wall = os.times(), time.perf_counter() - started
        user, system = after.user - before.user, after.system - before.system
        print(f"CPU times: user {magic_duration(user)}, sys: {magic_duration(system)}, "
              f"total: {magic_duration(user + system)}")
        print(f"Wall time: {magic_duration(wall)}")


class TimeitResult:
    """What `%timeit -o` gives, with the names of IPython's result."""

    def __init__(self, loops, repeat, all_runs, precision):
        import statistics
        self.loops, self.repeat, self.all_runs, self._precision = loops, repeat, all_runs, precision
        self.timings = [run / loops for run in all_runs]
        self.best, self.worst = min(self.timings), max(self.timings)
        self.average = statistics.fmean(self.timings)
        self.stdev = statistics.pstdev(self.timings)

    def __repr__(self):
        p, runs, loops = self._precision, self.repeat, self.loops
        return (f"{magic_duration(self.average, p)} ± {magic_duration(self.stdev, p)} per loop (mean ± std. dev. of "
                f"{runs} run{'s' * (runs != 1)}, {loops:,} loop{'s' * (loops != 1)} each)")


def magic_timeit(args, body, frame):
    import timeit
    options, rest = magic_options(args, OPTION_VALUES["timeit"], "timeit")
    statement, setup = (body, rest or "pass") if body is not None else (rest, "pass")
    if not statement.strip():
        return None
    timer = timeit.Timer(magic_translate(statement), magic_translate(setup), globals=magic_namespace(frame))
    repeat, precision = int(options.get("r", ["7"])[-1]), int(options.get("p", ["3"])[-1])
    if "n" in options:
        loops = int(options["n"][-1])
    else:
        # As IPython does, the loops are the first power of 10 that takes 0.2 s.
        for power in range(10):
            loops = 10 ** power
            if timer.timeit(loops) >= 0.2:
                break
    result = TimeitResult(loops, repeat, timer.repeat(repeat, loops), precision)
    if not options.get("q"):
        if result.worst > 4 * result.best and result.best > 0 and result.worst > 1e-6:
            print(f"The slowest run took {result.worst / result.best:.2f} times longer than the fastest. This could "
                  "mean that an intermediate result is being cached.")
        print(result)
    return result if options.get("o") else None


def magic_prun(args, body, line, frame):
    import cProfile, pstats
    options, rest = magic_options(args, OPTION_VALUES["prun"], "prun")
    code = body if body is not None else rest
    profile = cProfile.Profile()
    compiled = compile("\n" * line + magic_translate(code), running_file, "exec")
    try:
        profile.runctx(compiled, frame.f_globals, frame.f_locals)
    finally:
        stats = pstats.Stats(profile, stream=sys.stdout).strip_dirs()
        stats.sort_stats(*options.get("s", ["time"]))
        if not options.get("q"):
            limits = [float(n) if "." in n else int(n) if n.isdigit() else n for n in options.get("l", [])]
            stats.print_stats(*limits)
    return stats if options.get("r") else None


class CapturedIO:
    """What `%%capture` caught, with the names of IPython's result, which `show` or a call shows again."""

    def __init__(self, stdout, stderr, outputs):
        self.stdout, self.stderr, self.outputs = stdout, stderr, outputs

    def show(self):
        sys.stdout.write(self.stdout)
        sys.stderr.write(self.stderr)
        for output in self.outputs:
            display(output)

    __call__ = show


class RichOutput:
    """An output that `%%capture` caught, which shows as it was."""

    def __init__(self, data, metadata):
        self.data, self.metadata = data, metadata

    def _repr_mimebundle_(self, include=None, exclude=None):
        return self.data, self.metadata


def magic_capture(args, body, line, frame):
    options, rest = magic_options(args, "", "capture")
    out, err, outputs = io.StringIO(), io.StringIO(), []
    was = sys.stdout, sys.stderr
    if not options.get("no-stdout"):
        sys.stdout = out
    if not options.get("no-stderr"):
        sys.stderr = err
    if not options.get("no-display"):
        captures.append(outputs)
    try:
        value = magic_python(body, line, frame)
        if value is not None and not quiet(body):
            display(value)
    finally:
        sys.stdout, sys.stderr = was
        if not options.get("no-display"):
            captures.pop()
    captured = CapturedIO(out.getvalue(), err.getvalue(), [RichOutput(*output) for output in outputs])
    if rest.split():
        frame.f_globals[rest.split()[0]] = captured


def magic_writefile(args, body, frame):
    options, rest = magic_options(magic_expand(args, frame), "", "writefile")
    words = shlex.split(rest)
    if len(words) != 1:
        raise UsageError("%%writefile takes one file name.")
    path, append = os.path.expanduser(words[0]), bool(options.get("a") or options.get("append"))
    print(("Appending to " if append else "Overwriting " if os.path.exists(path) else "Writing ") + words[0])
    with open(path, "a" if append else "w", encoding="utf-8", newline="") as file:
        file.write(body if not body or body.endswith("\n") else body + "\n")


def magic_script(name, args, body, frame):
    options, rest = magic_options(magic_expand(args, frame), "", name, ("out", "err"))
    program = SCRIPTS[name] + shlex.split(rest)
    if not program:
        raise UsageError("%%script needs the program to run, as in %%script bash.")
    pipe = subprocess.PIPE
    sys.stdout.flush()
    sys.stderr.flush()
    finished = subprocess.run(program, input=body.encode(), stdout=pipe if "out" in options else None,
                              stderr=pipe if "err" in options else None)
    for key, stream in (("out", finished.stdout), ("err", finished.stderr)):
        if key in options:
            frame.f_globals[options[key]] = stream.decode(errors="replace")
    if finished.returncode and not options.get("no-raise-error"):
        raise subprocess.CalledProcessError(finished.returncode, " ".join(program))


def magic_shown(name, body):
    show({SHOWN_AS[name]: body, "text/plain": body.rstrip("\n")}, "display_data", raw=True)


def magic_figure_formats(value):
    formats = [value] if isinstance(value, str) else list(value)
    wrong = [f for f in formats if f not in FIGURE_FORMATS]
    if wrong:
        raise UsageError(f"The figure formats {', '.join(map(repr, wrong))} are not among "
                         f"{', '.join(sorted(FIGURE_FORMATS))}.")
    figure_formats[:] = ["jpeg" if f == "jpg" else f for f in formats]


def magic_set_matplotlib_formats(*formats, **kwargs):
    magic_figure_formats(formats)
    print_figure_kwargs.update(kwargs)


def magic_inline():
    """Draws pyplot's figures inline, with matplotlib-inline where IPython has it, and else with Agg."""
    import matplotlib
    chosen = os.environ.get("MPLBACKEND", "")
    name = chosen if chosen.lower() in INLINE_BACKENDS else default_backend()
    pyplot = sys.modules.get("matplotlib.pyplot")
    if pyplot is not None:
        pyplot.switch_backend(name)
    else:
        matplotlib.use(name)


def magic_matplotlib(args, frame):
    words = args.split()
    if "-l" in words or "--list" in words:
        print("Available matplotlib backends: inline, and those that matplotlib.use takes, which do not show here.")
        return
    gui = next((w for w in words if not w.startswith("-")), "inline")
    if gui in ("inline", "auto", "notebook", "nbagg"):
        return magic_inline()
    if gui in ("ipympl", "widget", "qt", "qt5", "qt6", "tk", "gtk", "gtk3", "gtk4", "wx", "osx", "macosx"):
        print(f"%matplotlib {gui} draws figures inline here, since the editor shows them as images.", file=sys.stderr)
        return magic_inline()
    import matplotlib
    matplotlib.use(gui)


def magic_pylab(args, frame):
    magic_inline()
    names = frame.f_globals
    exec("import numpy\nimport matplotlib\nfrom matplotlib import pylab, mlab, pyplot\nnp = numpy\nplt = pyplot\n",
         names)
    if "--no-import-all" not in args.split():
        exec("from matplotlib.pylab import *\nfrom numpy import *\n", names)


def magic_config(args, frame):
    found = re.fullmatch(r"\s*([\w.]+)\s*=\s*(.+?)\s*", args)
    if not found:
        return
    key, text = found.groups()
    if not key.startswith("InlineBackend."):
        return
    try:
        value = ast.literal_eval(text)
    except (ValueError, SyntaxError):
        value = eval(text, magic_namespace(frame))
    setting = key.split(".", 1)[1]
    if setting in ("figure_format", "figure_formats"):
        magic_figure_formats(value)
    elif setting == "print_figure_kwargs":
        print_figure_kwargs.clear()
        print_figure_kwargs.update(value)
    elif setting == "rc":
        import matplotlib
        matplotlib.rcParams.update(value)


def magic_load_ext(args, frame):
    for name in args.split():
        if name not in QUIET_EXTENSIONS:
            print(f"%load_ext {name} does nothing here, since the editor's kernel does not load IPython's extensions.",
                  file=sys.stderr)


def magic_dotenv(args, frame):
    try:
        import dotenv
    except ImportError:
        raise UsageError("%dotenv needs python-dotenv, which is not installed.") from None
    options, rest = magic_options(args, "", "dotenv")
    path = os.path.expanduser(rest.strip()) if rest.strip() else dotenv.find_dotenv(usecwd=True)
    dotenv.load_dotenv(path, override=bool(options.get("o")), verbose=bool(options.get("v")))


def magic_cd(args, frame):
    global previous_folder
    options, rest = magic_options(args, "", "cd")
    target = rest.strip().strip("'\"")
    if target == "-":
        if previous_folder is None:
            raise UsageError("%cd - has no folder to go back to.")
        target = previous_folder
    target = os.path.expanduser(target or "~")
    here = os.getcwd()
    try:
        os.chdir(target)
    except OSError as error:
        raise UsageError(f"%cd could not go to {target}: {error.strerror}.") from None
    previous_folder = here
    if not options.get("q"):
        print(os.getcwd())


def magic_env(args, frame):
    args = args.strip()
    if not args:
        return dict(os.environ)
    found = re.fullmatch(r"([^\s=]+)(?:\s*=\s*|\s+)(.*)", args)
    if not found:
        if args not in os.environ:
            raise UsageError(f"Environment does not have key: {args}")
        return os.environ[args]
    key, value = found.groups()
    os.environ[key] = value
    print(f"env: {key}={value}")


def magic_set_env(args, frame):
    found = re.fullmatch(r"(\S+)\s+(.*)", args.strip())
    if not found:
        raise UsageError("%set_env takes a name and a value, as in %set_env DEBUG 1.")
    os.environ[found.group(1)] = found.group(2)
    print(f"env: {found.group(1)}={found.group(2)}")


def magic_program(program, args, frame, install=()):
    """Runs `program` with `args`, adding `install` after an install, such as the environment to install into."""
    words = shlex.split(args)
    if words[:1] and words[0] in ("install", "remove", "uninstall", "update", "upgrade") or words[:2] == ["pip",
                                                                                                         "install"]:
        words += list(install)
    sys.stdout.flush()
    sys.stderr.flush()
    try:
        finished = subprocess.run([*program, *words])
    except FileNotFoundError:
        raise UsageError(f"`{program[0]}` is not on the PATH.") from None
    import importlib
    importlib.invalidate_caches()
    if words[:1] and words[0] in ("install", "uninstall", "remove") or words[:2] == ["pip", "install"]:
        print("Note: you may need to restart the kernel to use updated packages.")
    frame.f_globals["_exit_code"] = finished.returncode


def magic_run(args, frame):
    """Runs a script or a notebook in names of its own, then copies them into the cell's, as IPython's `%run` does.

    With `-i` the script runs in the cell's names, and `-m` runs a module.
    """
    import runpy
    options, rest = magic_options(args, OPTION_VALUES["run"], "run")
    words, names, argv = shlex.split(rest), frame.f_globals, sys.argv
    try:
        if "m" in options:
            sys.argv = [options["m"][-1], *words]
            found = runpy.run_module(options["m"][-1], run_name="__main__", alter_sys=True)
        elif not words:
            raise UsageError("%run takes the file to run.")
        else:
            path = os.path.expanduser(words[0])
            sys.argv = [path, *words[1:]]
            found = names if options.get("i") else {"__builtins__": builtins, "__file__": path}
            found["__name__"] = os.path.splitext(os.path.basename(path))[0] if options.get("n") else "__main__"
            with open(path, encoding="utf-8") as file:
                source = file.read()
            if path.endswith(".ipynb"):
                import json
                for cell in json.loads(source).get("cells", []):
                    code = cell.get("source", "")
                    code = "".join(code) if isinstance(code, list) else code
                    if cell.get("cell_type") == "code":
                        exec(compile(magic_translate(code), path, "exec"), found)
            else:
                exec(compile(source, path, "exec"), found)
    finally:
        sys.argv = argv
    if found is not names:
        names.update({k: v for k, v in found.items() if not k.startswith("__")})


def magic_user_names(frame):
    return [name for name, value in frame.f_globals.items()
            if not name.startswith("_") and not isinstance(value, types.ModuleType)]


def magic_who(args, frame):
    names = sorted(magic_user_names(frame))
    print("\t".join(names) if names else "Interactive namespace is empty.")


def magic_whos(args, frame):
    rows = [(name, type(frame.f_globals[name]).__name__, short.repr(frame.f_globals[name]))
            for name in sorted(magic_user_names(frame))]
    if not rows:
        print("Interactive namespace is empty.")
        return
    widths = [max(len(row[k]) for row in [("Variable", "Type", "Data/Info"), *rows]) for k in (0, 1)]
    print(f"{'Variable':<{widths[0]}}   {'Type':<{widths[1]}}   Data/Info")
    print("-" * (widths[0] + widths[1] + 18))
    for name, kind, value in rows:
        print(f"{name:<{widths[0]}}   {kind:<{widths[1]}}   {value}")


def magic_reset(args, frame, pattern=None):
    names = frame.f_globals
    for name in [n for n in list(names) if not n.startswith("__")]:
        if pattern is None or re.search(pattern, name):
            del names[name]


def magic_lsmagic(args, frame):
    print("Line magics:\n  " + "  ".join(f"%{name}" for name in sorted(LINE_MAGICS)))
    print("Cell magics:\n  " + "  ".join(f"%%{name}" for name in sorted(CELL_MAGICS)))


LINE_MAGICS = {
    "cd": magic_cd,
    "conda": lambda args, frame: magic_program(["conda"], args, frame, ["--prefix", sys.prefix, "--yes"]),
    "config": magic_config,
    "dotenv": magic_dotenv,
    "env": magic_env,
    "load_ext": magic_load_ext,
    "lsmagic": magic_lsmagic,
    "mamba": lambda args, frame: magic_program(["mamba"], args, frame, ["--prefix", sys.prefix, "--yes"]),
    "matplotlib": magic_matplotlib,
    "micromamba": lambda args, frame: magic_program(["micromamba"], args, frame, ["--prefix", sys.prefix, "--yes"]),
    "pip": lambda args, frame: magic_program([sys.executable, "-m", "pip"], args, frame),
    "pwd": lambda args, frame: os.getcwd(),
    "pylab": magic_pylab,
    "reload_ext": magic_load_ext,
    "reset": lambda args, frame: magic_reset(args, frame),
    "reset_selective": lambda args, frame: magic_reset(args, frame, magic_options(args, "", "reset")[1].strip()),
    "run": magic_run,
    "set_env": magic_set_env,
    "sx": lambda args, frame: _ded_magic.run_shell(magic_expand(args, frame), True, frame),
    "system": lambda args, frame: _ded_magic.run_shell(magic_expand(args, frame), True, frame),
    "unload_ext": lambda args, frame: None,
    "uv": lambda args, frame: magic_program(["uv"], args, frame, ["--python", sys.executable]),
    "who": magic_who,
    "who_ls": lambda args, frame: sorted(magic_user_names(frame)),
    "whos": magic_whos,
}
# The line magics whose line is code, whose `{}` and `$` are Python's rather than names to expand.
UNEXPANDED = {"config", "time", "timeit", "prun"}
CELL_MAGICS = {"capture", "file", "prun", "time", "timeit", "writefile", *SCRIPTS, *SHOWN_AS}


class Magics:
    """The calls that a cell's magics and shell escapes become in the output of `magic_translate`."""

    def __call__(self, *args):
        """Stands for a magic in the analysis of a cell, which never runs."""

    def line(self, name, args):
        frame = sys._getframe(1)
        line = frame.f_lineno - 1
        if name in ("time", "timeit", "prun"):
            if name == "time":
                return magic_time(args, line, frame)
            if name == "timeit":
                return magic_timeit(args, None, frame)
            return magic_prun(args, None, line, frame)
        if name in IGNORED:
            return None
        if name in UNSUPPORTED:
            raise UsageError(f"%{name} is not supported in the editor's notebooks.")
        if name in SHELL_ALIASES:
            return self.run_shell(f"{SHELL_ALIASES[name]} {magic_expand(args, frame)}".strip(), False, frame)
        if name not in LINE_MAGICS:
            raise UsageError(f"Line magic function `%{name}` not found.")
        return LINE_MAGICS[name](args if name in UNEXPANDED else magic_expand(args, frame), frame)

    def cell(self, name, args, body, line):
        frame = sys._getframe(1)
        if name == "time":
            return magic_time(body, line, frame)
        if name == "timeit":
            return magic_timeit(args, body, frame)
        if name == "prun":
            return magic_prun(args, body, line, frame)
        if name == "capture":
            return magic_capture(args, body, line, frame)
        if name in ("writefile", "file"):
            return magic_writefile(args, body, frame)
        if name in SCRIPTS:
            return magic_script(name, args, body, frame)
        if name in SHOWN_AS:
            return magic_shown(name, body)
        if name in ("debug", "sx", "system"):
            raise UsageError(f"%%{name} is not supported in the editor's notebooks.")
        raise UsageError(f"Cell magic `%%{name}` not found.")

    def shell(self, command, capture):
        frame = sys._getframe(1)
        return self.run_shell(magic_expand(command, frame), capture, frame)

    def run_shell(self, command, capture, frame):
        """Runs `command` in the user's shell, and gives the lines that it printed where `capture` is true."""
        sys.stdout.flush()
        sys.stderr.flush()
        # Windows runs a shell line in cmd.exe, which `shell=True` starts without an executable.
        shell = None if os.name == "nt" else os.environ.get("SHELL") or "/bin/sh"
        finished = subprocess.run(command, shell=True, executable=shell, stdout=subprocess.PIPE if capture else None)
        frame.f_globals["_exit_code"] = finished.returncode
        if capture:
            return finished.stdout.decode(errors="replace").splitlines()
        return None


builtins._ded_magic = _ded_magic = Magics()
