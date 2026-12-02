// The editor's own script in every page that it shows, which runs even where the page may not run its own.
//
// - A click on a web link goes to the system's browser, and the page's scroll lasts through a reload.
// - ⌘F, Escape and clicks go to the editor, which keeps the keys of the find bar.
// - `dedFind` searches the page's text for the find bar, over helpers that a page such as the PDF viewer reuses.
(() => {
  const post = (message) => window.ipc?.postMessage(message);

  document.addEventListener("click", (event) => {
    const link = event.target instanceof Element && event.target.closest("a[href]");
    if (link && /^(https?|mailto):/i.test(link.href)) {
      event.preventDefault();
      post(`open ${link.href}`);
    }
  }, true);
  addEventListener("pagehide", () => {
    window.name = JSON.stringify({ dedScroll: [location.href, scrollX, scrollY] });
  });
  addEventListener("load", () => {
    try {
      const [href, x, y] = JSON.parse(window.name).dedScroll;
      if (href === location.href) scrollTo(x, y);
    } catch {}
  });

  document.addEventListener("keydown", (event) => {
    const command = event.metaKey || event.ctrlKey;
    if (command && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "f") {
      event.preventDefault();
      post("key find");
    } else if (event.key === "Escape") {
      post("key escape");
    }
  }, true);
  document.addEventListener("pointerdown", () => post("focus"), true);

  // A pinch magnifies the page as the webview does natively, which scales the page as drawn and rewraps nothing. A
  // page that zooms its own content, such as the PDF viewer, takes the pinch instead as `dedPinch`, and only then is
  // the native magnification cancelled.
  //
  // WebKit on macOS reports a trackpad's pinch as gesture events. WebView2 and WebKitGTK report it as the wheel
  // with Ctrl held, and a pause ends such a pinch.
  let pausing = 0;
  addEventListener("wheel", (event) => {
    if (!window.dedPinch || (!event.ctrlKey && !event.metaKey)) return;
    event.preventDefault();
    const [x, y] = [event.clientX, event.clientY];
    window.dedPinch(Math.exp(-event.deltaY / 100), x, y, pausing ? "change" : "start");
    clearTimeout(pausing);
    pausing = setTimeout(() => {
      pausing = 0;
      window.dedPinch(1, x, y, "end");
    }, 150);
  }, { passive: false, capture: true });
  let gesture = 1;
  const gestured = (phase) => (event) => {
    if (!window.dedPinch) return;
    event.preventDefault();
    const by = phase === "change" ? event.scale / gesture : 1;
    gesture = phase === "start" ? 1 : event.scale;
    window.dedPinch(by, event.clientX, event.clientY, phase);
  };
  addEventListener("gesturestart", gestured("start"), true);
  addEventListener("gesturechange", gestured("change"), true);
  addEventListener("gestureend", gestured("end"), true);

  // The most matches that a find keeps, past which a page's highlights would slow it down.
  const LIMIT = 10000;
  const SKIPPED = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "TEXTAREA", "SELECT"]);

  // Joins the text under `root` in document order, with a line break for each <br>, and notes where each node starts.
  window.dedText = (root) => {
    const nodes = [];
    const starts = [];
    let text = "";
    // A skipped element's text is not the page's, so the walk rejects all of it.
    const accept = (node) => {
      if (node.nodeType !== Node.ELEMENT_NODE || node.tagName === "BR") return NodeFilter.FILTER_ACCEPT;
      return SKIPPED.has(node.tagName) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_SKIP;
    };
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, { acceptNode: accept });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node.nodeType === Node.ELEMENT_NODE) {
        text += "\n";
        continue;
      }
      nodes.push(node);
      starts.push(text.length);
      text += node.data;
    }
    return { nodes, starts, text };
  };

  // Finds the text node and the offset within it of the char at `offset` of a `dedText`, clamped to the node's end.
  window.dedLocate = (joined, offset) => {
    let [low, high] = [0, joined.starts.length - 1];
    while (low < high) {
      const middle = (low + high + 1) >> 1;
      if (joined.starts[middle] <= offset) low = middle;
      else high = middle - 1;
    }
    const node = joined.nodes[low];
    return [node, Math.min(offset - joined.starts[low], node.length)];
  };

  // Makes the expression of a find's query, which throws where a regular expression does not parse.
  window.dedPattern = (find) => {
    let source = find.regex ? find.query : find.query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    if (find.word) source = `\\b(?:${source})\\b`;
    return new RegExp(source, find.case ? "gu" : "giu");
  };

  // Lists the start and the end of each match of `pattern` in `text`, up to `limit`, skipping empty matches.
  window.dedMatches = (pattern, text, limit = LIMIT) => {
    const found = [];
    for (const match of text.matchAll(pattern)) {
      if (found.length >= limit) break;
      if (match[0].length > 0) found.push([match.index, match.index + match[0].length]);
    }
    return found;
  };

  // Sets the colors of the marks to those of the editor's find, which every call of `dedFind` hands over.
  window.dedMarks = (colors) => {
    if (!colors) return;
    let style = document.getElementById("ded-find-style");
    if (!style) {
      style = document.createElement("style");
      style.id = "ded-find-style";
      (document.head || document.documentElement).append(style);
    }
    style.textContent = `::highlight(ded-find) { background-color: ${colors.otherGround}; color: ${colors.otherText}; }`
      + ` ::highlight(ded-find-current) { background-color: ${colors.currentGround}; color: ${colors.currentText}; }`;
  };

  // Scrolls `range` into the middle of the window, unless it is in view already.
  window.dedReveal = (range) => {
    const rect = range.getBoundingClientRect();
    const across = rect.left < 0 || rect.right > innerWidth;
    if (rect.top < 0 || rect.bottom > innerHeight || across) {
      scrollBy({ top: rect.top - innerHeight / 2, left: across ? rect.left - innerWidth / 2 : 0 });
    }
  };

  // Marks `ranges` and the range at `current`, and scrolls the current one into the middle of the window where `reveal`.
  //
  // The marks are CSS highlights where the webview has them, and else the current match is the selection.
  window.dedPaint = (ranges, current, reveal = true) => {
    const highlights = window.CSS?.highlights && window.Highlight;
    if (highlights) {
      CSS.highlights.set("ded-find", new Highlight(...ranges));
      CSS.highlights.set("ded-find-current", new Highlight(...(ranges[current] ? [ranges[current]] : [])));
    }
    const range = ranges[current];
    if (!range || !reveal) return;
    if (!highlights) {
      const selection = getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
    }
    window.dedReveal(range);
  };

  window.dedReport = (found) => post(`found ${JSON.stringify(found)}`);

  // The find over the page's own text, which keeps its matches as ranges until the next search.
  let ranges = [];
  let current = -1;
  window.dedFind = (find) => {
    window.dedMarks(find?.colors);
    if (!find || !find.query) {
      ranges = [];
      current = -1;
      window.dedPaint([], -1);
      return window.dedReport({ total: 0, current: null });
    }
    if (find.step && ranges.length) {
      current = (current + find.step + ranges.length) % ranges.length;
    } else {
      let pattern;
      try {
        pattern = window.dedPattern(find);
      } catch {
        ranges = [];
        window.dedPaint([], -1);
        return window.dedReport({ total: 0, current: null, wrong: "Not a regular expression" });
      }
      const joined = window.dedText(document.body || document.documentElement);
      ranges = window.dedMatches(pattern, joined.text).map(([start, end]) => {
        const range = document.createRange();
        range.setStart(...window.dedLocate(joined, start));
        range.setEnd(...window.dedLocate(joined, end));
        return range;
      });
      // A new search lands on the first match at or below the top of the window, as a code view's find does.
      current = ranges.findIndex((range) => range.getBoundingClientRect().bottom >= 0);
      if (current < 0 && ranges.length) current = 0;
    }
    window.dedPaint(ranges, current);
    window.dedReport({ total: ranges.length, current: current >= 0 ? current : null });
  };
})();
