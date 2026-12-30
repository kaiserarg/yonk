// Copy buttons for the commands on the page. Without JavaScript they stay hidden.
(function () {
  "use strict";
  if (!navigator.clipboard) return;
  document.querySelectorAll("button[data-copy]").forEach(function (button) {
    var label = button.textContent;
    button.hidden = false;
    button.addEventListener("click", function () {
      navigator.clipboard.writeText(button.getAttribute("data-copy")).then(function () {
        button.textContent = "Copied";
      }, function () {
        button.textContent = "Press Ctrl+C";
      }).then(function () {
        setTimeout(function () { button.textContent = label; }, 1600);
      });
    });
  });
})();

// The Git / Yonk switch over the merge. Without JavaScript both results show.
(function () {
  "use strict";
  document.querySelectorAll("[data-switch]").forEach(function (root) {
    var buttons = root.querySelectorAll("[data-show]");
    function show(name) {
      buttons.forEach(function (b) {
        b.setAttribute("aria-pressed", String(b.getAttribute("data-show") === name));
      });
      root.querySelectorAll("[data-result]").forEach(function (f) {
        f.hidden = f.getAttribute("data-result") !== name;
      });
    }
    buttons.forEach(function (b) {
      b.addEventListener("click", function () { show(b.getAttribute("data-show")); });
    });
    root.querySelector(".switch").hidden = false;
    root.classList.add("js");
    show("yonk");
  });
})();

// The filter over the list of commands. Without JavaScript it stays hidden.
(function () {
  "use strict";
  var input = document.getElementById("filter");
  if (!input) return;
  input.parentNode.hidden = false;
  input.addEventListener("input", function () {
    var words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
    var left = 0;
    document.querySelectorAll("[data-group]").forEach(function (group) {
      var any = false;
      group.querySelectorAll("li").forEach(function (item) {
        var text = item.textContent.toLowerCase();
        var hit = words.every(function (w) { return text.indexOf(w) >= 0; });
        item.hidden = !hit;
        if (hit) { any = true; left += 1; }
      });
      group.hidden = !any;
    });
    document.getElementById("no-match").textContent = left ? "" : "No command matches.";
  });
})();
