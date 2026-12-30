// The theme: dark unless the reader picked light with the header's button.
// Also closes the header's menu; it opens without JavaScript.
// Loaded in <head> before the stylesheet, so a light reader sees no dark flash.
(function () {
  "use strict";
  var root = document.documentElement;
  var store = null;
  // Storage can be blocked; the button then works for this page only.
  try { store = window.localStorage; } catch (e) { /* dark by default */ }
  function saved() {
    try { return store && store.getItem("yonk-theme"); } catch (e) { return null; }
  }
  function apply(theme) {
    if (theme === "light") root.setAttribute("data-theme", "light");
    else root.removeAttribute("data-theme");
  }
  apply(saved());
  document.addEventListener("DOMContentLoaded", function () {
    var button = document.querySelector(".theme");
    if (!button) return;
    function label() {
      var light = root.getAttribute("data-theme") === "light";
      button.setAttribute("aria-label", light ? "Use dark theme" : "Use light theme");
    }
    button.addEventListener("click", function () {
      var next = root.getAttribute("data-theme") === "light" ? "dark" : "light";
      apply(next);
      label();
      try { if (store) store.setItem("yonk-theme", next); } catch (e) { /* not remembered */ }
    });
    label();
    button.hidden = false;
  });
})();

(function () {
  "use strict";
  document.addEventListener("DOMContentLoaded", function () {
    var menu = document.querySelector(".menu");
    if (!menu) return;
    document.addEventListener("click", function (e) {
      if (!menu.contains(e.target)) menu.open = false;
    });
    menu.addEventListener("focusout", function (e) {
      if (e.relatedTarget && !menu.contains(e.relatedTarget)) menu.open = false;
    });
    document.addEventListener("keydown", function (e) {
      if (e.key !== "Escape" || !menu.open) return;
      menu.open = false;
      menu.querySelector("summary").focus();
    });
  });
})();
