"""A small language server that stands in for a real one in the tests, run as `language_server.py NAME`.

NAME picks a row of SERVERS, which says how that server differs from the others. A server without a row only follows
the texts that it is sent. The answers are worked out from the text of each file, so a test may open any text:

  - A pattern of the language finds each definition, and every use of a name leads to the first definition of the name.
  - A name that is neither defined nor known to the language is a diagnostic, where the server reports such names.
  - Each name, keyword, string and number is a semantic token.
  - Each argument of a call to a function of the file is hinted with the name of the parameter, where the server hints names.

The order of the messages is that of the real servers:

  - ty asks for its configuration, and analyzes no file until the client answers.
  - gopls hints only where its initialization options turn the hints on.
  - tsgo asks for its configuration, and hints only where the answer turns the hints on.
  - rust-analyzer loads the project in tasks that it reports, each of which ends once the client answers its request to
    create the task's token. It does not find definitions or know libraries until the last task ends.
"""

import builtins
import json
import keyword
import re
import sys

TYPES = ["namespace", "class", "function", "parameter", "variable", "macro", "keyword", "string", "number"]
DEFINITION, LIBRARY = 1, 2

PYTHON = {
    "keywords": {*keyword.kwlist, *keyword.softkwlist},
    "known": {*dir(builtins), "__file__", "self", "cls"},
    "comment": r"#.*",
    "string": r"(?s:'''.*?'''|\"\"\".*?\"\"\")|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"",
    "defines": [
        ("function", r"\bdef\s+(\w+)"),
        ("class", r"\bclass\s+(\w+)"),
        ("namespace", r"\bimport\s+([^#\n]+)"),
        ("parameter", r"\bdef\s+\w+\s*\(([^)]*)\)"),
        ("parameter", r"\blambda\s+([^:]*):"),
        ("variable", r"\bfor\s+(.+?)\s+in\b"),
        ("variable", r"\bas\s+(\w+)"),
        ("variable", r"(\w+)\s*:=|(\w+)\s*(?::[^=\n]+)?=(?!=)"),
        ("variable", r"(?m)^\s*(\w+(?:\s*,\s*\w+)+)\s*="),
    ],
}
RUST = {
    "keywords": set(
        "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move "
        "mut pub ref return self Self static struct super trait true type unsafe use where while".split()
    ),
    "known": set(),
    "comment": r"//.*|(?s:/\*.*?\*/)",
    "string": r"\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\\n])'",
    "defines": [
        ("function", r"\bfn\s+(\w+)"),
        ("class", r"\b(?:struct|enum|trait|type)\s+(\w+)"),
        ("namespace", r"\bmod\s+(\w+)"),
        ("variable", r"\b(?:let|const|static)\s+(?:mut\s+)?(\w+)"),
    ],
}
C = {
    "keywords": set(
        "auto break case char const continue default do double else enum extern float for goto if int long register return "
        "short signed sizeof static struct switch typedef union unsigned void volatile while".split()
    ),
    "known": {"NULL", "printf"},
    "comment": r"//.*|(?s:/\*.*?\*/)|(?m:^\s*#.*)",
    "string": r"\"(?:\\.|[^\"\\\n])*\"|'(?:\\.|[^'\\\n])'",
    "defines": [
        ("function", r"\b\w+[\s*]+(\w+)\s*\([^;{]*\)\s*\{"),
        ("variable", r"\b(?:int|char|long|short|float|double|unsigned|struct\s+\w+|\w+_t)[\s*]+(\w+)\s*[=;,)\[]"),
    ],
}

GO = {
    "keywords": set(
        "break case chan const continue default defer else fallthrough for func go goto if import interface map package "
        "range return select struct switch type var".split()
    ),
    "known": {"int", "string", "bool", "error", "nil", "true", "false", "len", "append", "fmt"},
    "comment": r"//.*|(?s:/\*.*?\*/)",
    "string": r"\"(?:\\.|[^\"\\\n])*\"|`[^`]*`",
    "defines": [
        ("function", r"\bfunc\s+(\w+)"),
        ("variable", r"(\w+(?:\s*,\s*\w+)*)\s*:="),
    ],
    # The parameters of a function, by the name before each type, such as `a` and `b` of `a, b int`.
    "signature": r"\bfunc\s+(\w+)\s*(?:\[[^\]]*\])?\(",
    "parameter": r"^\s*(\w+)",
}
SCRIPT = {
    "keywords": set(
        "async await break case catch class const continue default do else export extends false finally for function if "
        "import in let new null return switch this throw true try typeof undefined var void while".split()
    ),
    "known": {"console", "Math", "Map", "number", "string"},
    "comment": r"//.*|(?s:/\*.*?\*/)",
    "string": r"\"(?:\\.|[^\"\\\n])*\"|'(?:\\.|[^'\\\n])*'|`[^`]*`",
    "defines": [
        ("function", r"\bfunction\s+(\w+)"),
        ("variable", r"\b(?:const|let|var)\s+(\w+)"),
    ],
    "signature": r"\bfunction\s+(\w+)\s*(?:<[^>]*>)?\(",
    "parameter": r"^\s*(?:\.\.\.)?(\w+)",
}

SERVERS = {
    "ty": {
        "language": PYTHON,
        "source": "ty",
        "undefined": ("unresolved-reference", "Name `{}` used when not defined"),
        "configures": ["ty"],
    },
    "rust-analyzer": {
        "language": RUST,
        "source": "rust-analyzer",
        "tasks": ["Fetching", "Roots Scanned", "Indexing"],
    },
    "gopls": {
        "language": GO,
        "source": "compiler",
        # gopls labels a name with its colon, as `f:`.
        "hints": lambda server: server.options.get("hints", {}).get("parameterNames") is True,
        "label": lambda name, link: [{"value": f"{name}:"}],
        "provider": {},
    },
    "tsgo": {
        "language": SCRIPT,
        "source": "ts",
        "configures": ["js/ts", "typescript", "javascript", "editor"],
        # tsgo hints literals alone where the names are enabled for `literals`, and every argument for `all`.
        "hints": lambda server: (server.configuration[0] or {}).get("inlayHints", {}).get("parameterNames", {}).get("enabled")
        == "all",
        "label": lambda name, link: [{"value": name, "location": link}, {"value": ":"}],
        "provider": True,
    },
    "clangd": {
        "language": C,
        "source": "clang",
        "undefined": ("undeclared_var_use", "Use of undeclared identifier '{}'"),
    },
}


def position(text, offset):
    """The position of a char, whose column counts chars because the server picks UTF-32."""
    line = text.count("\n", 0, offset)
    return {"line": line, "character": offset - (text.rfind("\n", 0, offset) + 1)}


def offset_of(text, at):
    lines = text.split("\n")
    if at["line"] >= len(lines):
        return len(text)
    return sum(len(line) + 1 for line in lines[: at["line"]]) + min(at["character"], len(lines[at["line"]]))


def span(text, start, end):
    return {"start": position(text, start), "end": position(text, end)}


def arguments(text, code, start):
    """The span of each argument of the brackets that open before `start`, without the spaces around it.

    `code` is `text` without its comments and strings, whose brackets do not count.
    """
    spans, depth, at = [], 0, start
    for offset in range(start, len(code)):
        c = code[offset]
        if c in "([{":
            depth += 1
        elif c in ")]}" and depth:
            depth -= 1
        elif c in ",)]}" and depth == 0:
            argument = text[at:offset]
            if argument.strip():
                spans.append((at + len(argument) - len(argument.lstrip()), at + len(argument.rstrip())))
            if c != ",":
                break
            at = offset + 1
    return spans


class Analysis:
    """The words of a text as (start, end, kind), and where each name of the text is first defined."""

    def __init__(self, language, text):
        self.language, self.text, self.words, self.definitions = language, text, [], {}
        pattern = f"(?P<comment>{language['comment']})|(?P<string>{language['string']})|(?P<number>\\b\\d[\\w.]*)|(?P<name>[^\\W\\d]\\w*)"
        # A blanked text keeps each offset, and no pattern finds a definition in a comment or a string.
        code = list(text)
        for found in re.finditer(pattern, text):
            if found.lastgroup in ("comment", "string"):
                code[found.start() : found.end()] = ["\n" if c == "\n" else " " for c in found.group()]
            if found.lastgroup != "comment":
                self.words.append((*found.span(), found.lastgroup))
        self.code = "".join(code)
        for kind, pattern in language["defines"]:
            for found in re.finditer(pattern, self.code):
                group = found.lastindex
                for name in re.finditer(r"[^\W\d]\w*", found.group(group)):
                    if name.group() not in language["keywords"]:
                        start = found.start(group) + name.start()
                        known = self.definitions.get(name.group())
                        if known is None or start < known[0]:
                            self.definitions[name.group()] = (start, kind)

    def definition(self, offset):
        for start, end, kind in self.words:
            if kind == "name" and start <= offset <= end:
                found = self.definitions.get(self.text[start:end])
                return found and (found[0], found[0] + end - start)
        return None

    def undefined(self):
        for start, end, kind in self.words:
            name = self.text[start:end]
            member = self.code[:start].rstrip(" ").endswith((".", "->"))
            if kind == "name" and not member and name not in self.definitions:
                if name not in self.language["keywords"] and name not in self.language["known"]:
                    yield name, start, end

    def hints(self, uri, label):
        """The name of each parameter before its argument, in a call of a function of the text."""
        if "signature" not in self.language:
            return
        functions = {}
        for found in re.finditer(self.language["signature"], self.code):
            parameters = []
            for start, end in arguments(self.text, self.code, found.end()):
                name = re.match(self.language["parameter"], self.code[start:end])
                if name:
                    parameters.append((name.group(1), start + name.start(1)))
            functions[found.group(1)] = (found.start(1), parameters)
        for found in re.finditer(r"\b(\w+)\s*\(", self.code):
            if found.group(1) not in functions or functions[found.group(1)][0] == found.start(1):
                continue
            parameters = functions[found.group(1)][1]
            for (start, _), (name, at) in zip(arguments(self.text, self.code, found.end()), parameters):
                link = {"uri": uri, "range": span(self.text, at, at + len(name))}
                yield {"position": position(self.text, start), "label": label(name, link), "kind": 2, "paddingRight": True}

    def tokens(self, libraries):
        """Each semantic token as its line, column, length, type and modifiers, before the protocol's relative form."""
        for start, end, kind in self.words:
            name, modifiers = self.text[start:end], 0
            if kind == "name":
                if name in self.language["keywords"]:
                    kind = "keyword"
                elif name in self.definitions:
                    first, kind = self.definitions[name]
                    modifiers = DEFINITION if first == start else 0
                elif name in self.language["known"] and libraries:
                    kind, modifiers = "function", LIBRARY
                elif self.language is RUST and self.code[end : end + 1] == "!" and libraries:
                    kind, modifiers = "macro", LIBRARY
                else:
                    continue
            # A token stays on one line, so a string over several lines is a token for each.
            for line in re.finditer(r"[^\n]+", self.text[start:end]):
                at = position(self.text, start + line.start())
                yield at["line"], at["character"], len(line.group()), TYPES.index(kind), modifiers


class Server:
    def __init__(self, name):
        self.name = name
        self.row = SERVERS.get(name, {})
        self.tasks = list(self.row.get("tasks", []))
        # It analyzes no file until it is configured and answers with less until it has loaded the project.
        self.configured = "configures" not in self.row
        self.options, self.configuration = {}, [None]
        self.texts = {}
        self.waiting = {}
        self.request_count = 0

    @property
    def loaded(self):
        return not self.tasks

    def send(self, **message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
        sys.stdout.buffer.flush()

    def request(self, method, params, then):
        """Sends a request of the server's own, whose answer calls `then`."""
        self.waiting[self.request_count] = then
        self.send(id=self.request_count, method=method, params=params)
        self.request_count += 1

    def progress(self, token, **value):
        self.send(method="$/progress", params={"token": token, "value": value})

    def load(self):
        """Begins the next task of loading the project, or says that the project is loaded where none is left."""
        if self.loaded:
            self.request("workspace/inlayHint/refresh", None, lambda _: None)
            for uri in self.texts:
                self.publish(uri)
            return
        title = self.tasks[0]
        token = f"{self.name}/{title}"

        def end(_):
            self.progress(token, kind="end")
            self.tasks.pop(0)
            self.load()

        self.request("window/workDoneProgress/create", {"token": token}, end)
        self.progress(token, kind="begin", title=title, cancellable=False, percentage=0)

    def configure(self, configuration):
        self.configured, self.configuration = True, configuration
        if "hints" in self.row:
            self.request("workspace/inlayHint/refresh", None, lambda _: None)
        for uri in self.texts:
            self.publish(uri)

    def analysis(self, uri):
        return Analysis(self.row["language"], self.texts[uri][1])

    def publish(self, uri):
        if not self.row or not self.configured or not self.loaded:
            return
        version, text = self.texts[uri]
        items = []
        if "undefined" in self.row:
            code, message = self.row["undefined"]
            for name, start, end in self.analysis(uri).undefined():
                items.append({
                    "range": span(text, start, end),
                    "severity": 1,
                    "code": code,
                    "source": self.row["source"],
                    "message": message.format(name),
                    "relatedInformation": [],
                })
        params = {"uri": uri, "version": version, "diagnostics": items}
        self.send(method="textDocument/publishDiagnostics", params=params)

    def capabilities(self):
        capabilities = {
            "positionEncoding": "utf-32",
            "textDocumentSync": {"openClose": True, "change": 2, "save": {}},
        }
        if self.row:
            legend = {"tokenTypes": TYPES, "tokenModifiers": ["definition", "defaultLibrary"]}
            capabilities["definitionProvider"] = True
            capabilities["semanticTokensProvider"] = {"full": True, "legend": legend}
        if "hints" in self.row:
            capabilities["inlayHintProvider"] = self.row["provider"]
        return capabilities

    def initialize(self, params):
        self.options = params.get("initializationOptions") or {}
        version = {"name": self.name, "version": "0.0.0 (fake)"}
        return {"capabilities": self.capabilities(), "serverInfo": version}

    def definition(self, params):
        uri = params["textDocument"]["uri"]
        text = self.texts[uri][1]
        found = self.loaded and self.analysis(uri).definition(offset_of(text, params["position"]))
        return [{"uri": uri, "range": span(text, *found)}] if found else []

    def tokens(self, params):
        data, line, column = [], 0, 0
        for at, start, length, kind, modifiers in self.analysis(params["textDocument"]["uri"]).tokens(self.loaded):
            column = column if at == line else 0
            data += [at - line, start - column, length, kind, modifiers]
            line, column = at, start
        return {"data": data}

    def hints(self, params):
        uri = params["textDocument"]["uri"]
        if not self.configured or not self.row["hints"](self):
            return []
        return list(self.analysis(uri).hints(uri, self.row["label"]))

    def initialized(self, params):
        if "configures" in self.row:
            items = [{"section": section} for section in self.row["configures"]]
            self.request("workspace/configuration", {"items": items}, self.configure)
        if self.tasks:
            self.load()

    def opened(self, params):
        document = params["textDocument"]
        self.texts[document["uri"]] = (document["version"], document["text"])
        self.publish(document["uri"])

    def changed(self, params):
        uri = params["textDocument"]["uri"]
        _, text = self.texts[uri]
        for change in params["contentChanges"]:
            if "range" in change:
                start, end = (offset_of(text, change["range"][side]) for side in ("start", "end"))
                text = text[:start] + change["text"] + text[end:]
            else:
                text = change["text"]
        self.texts[uri] = (params["textDocument"]["version"], text)
        self.publish(uri)

    def closed(self, params):
        self.texts.pop(params["textDocument"]["uri"], None)

    def read(self, message):
        method, params = message.get("method"), message.get("params")
        if method is None:
            self.waiting.pop(message["id"])(message.get("result"))
        elif "id" not in message:
            notifications = {
                "initialized": self.initialized,
                "textDocument/didOpen": self.opened,
                "textDocument/didChange": self.changed,
                "textDocument/didClose": self.closed,
            }
            if method in notifications:
                notifications[method](params)
        else:
            requests = {"initialize": self.initialize, "shutdown": lambda _: None}
            if self.row:
                requests["textDocument/definition"] = self.definition
                requests["textDocument/semanticTokens/full"] = self.tokens
            if "hints" in self.row:
                requests["textDocument/inlayHint"] = self.hints
            if method in requests:
                self.send(id=message["id"], result=requests[method](params))
            else:
                error = {"code": -32601, "message": f"{self.name} does not know {method}"}
                self.send(id=message["id"], error=error)


def main():
    server = Server(sys.argv[1])
    stdin = sys.stdin.buffer
    while line := stdin.readline():
        length = int(line.split(b":")[1])
        stdin.readline()
        message = json.loads(stdin.read(length))
        if message.get("method") == "exit":
            return
        server.read(message)


if __name__ == "__main__":
    main()
