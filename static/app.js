// Progressive enhancement: theme toggle, copy buttons and the byte counter. Pages work without it.
(function () {
  var root = document.documentElement;
  var media = window.matchMedia("(prefers-color-scheme: dark)");

  function current() {
    var t = root.getAttribute("data-theme");
    return t === "light" || t === "dark" ? t : media.matches ? "dark" : "light";
  }

  var toggle = document.getElementById("theme-toggle");
  function sync() {
    if (toggle) {
      var dark = current() === "dark";
      toggle.setAttribute("aria-pressed", dark ? "true" : "false");
      toggle.setAttribute("aria-label", dark ? "Switch to light mode" : "Switch to dark mode");
    }
  }
  if (toggle) {
    toggle.addEventListener("click", function () {
      var next = current() === "dark" ? "light" : "dark";
      root.setAttribute("data-theme", next);
      try { localStorage.setItem("theme", next); } catch (e) { /* ignore */ }
      sync();
    });
  }
  media.addEventListener("change", sync);
  sync();

  function flash(btn, text) {
    var old = btn.textContent;
    btn.textContent = text;
    setTimeout(function () { btn.textContent = old; }, 1500);
  }
  function copy(btn, text) {
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(text).then(function () { flash(btn, "Copied"); }, function () { flash(btn, "Copy failed"); });
    } else {
      var ta = document.createElement("textarea");
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand("copy"); flash(btn, "Copied"); } catch (e) { flash(btn, "Copy failed"); }
      ta.remove();
    }
  }
  document.querySelectorAll("[data-copy]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var input = document.getElementById(btn.getAttribute("data-copy"));
      if (input) copy(btn, input.value);
    });
  });
  document.querySelectorAll("[data-copy-code]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var pre = document.getElementById(btn.getAttribute("data-copy-code"));
      if (!pre) return;
      var lines = Array.prototype.map.call(pre.querySelectorAll(".line"), function (l) { return l.textContent; });
      copy(btn, lines.join("\n"));
    });
  });

  var content = document.getElementById("content");
  var counter = document.getElementById("byte-count");
  if (content && counter) {
    var max = Number(counter.getAttribute("data-max"));
    var enc = new TextEncoder();
    var update = function () {
      var n = enc.encode(content.value.replace(/\r?\n/g, "\n")).length;
      counter.textContent = (n / 1024).toFixed(1) + " KiB used";
      counter.classList.toggle("over", n > max);
    };
    content.addEventListener("input", update);
    update();
  }
})();
