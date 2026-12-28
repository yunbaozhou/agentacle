// Runs before first paint so the window never flashes the wrong theme.
// Kept as a file (not inline) so the Content Security Policy can forbid
// inline scripts outright.
(function () {
  // Settings saved under the app's earlier name (RuntimeDeck, command `rtd`)
  // are copied to the current key names once, so nothing resets after the
  // rename. Runs first because the theme below is one of those settings.
  try {
    var renamed = [["runtimedeck-", "agentacle-"], ["rtd.", "agt."]];
    for (var i = localStorage.length - 1; i >= 0; i--) {
      var key = localStorage.key(i);
      for (var j = 0; key && j < renamed.length; j++) {
        if (key.indexOf(renamed[j][0]) !== 0) continue;
        var next = renamed[j][1] + key.slice(renamed[j][0].length);
        if (localStorage.getItem(next) === null) {
          localStorage.setItem(next, localStorage.getItem(key));
        }
      }
    }
  } catch (error) {
    // Storage can be unavailable; the defaults below still apply.
  }

  var root = document.documentElement;
  var stored = localStorage.getItem("agentacle-theme");
  var theme =
    stored === "light" || stored === "dark" || stored === "system"
      ? stored
      : "system";
  var resolved =
    theme === "system"
      ? window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light"
      : theme;

  root.classList.add(resolved);

})();
