// Sets the theme before the first paint. A file, because the page allows no inline scripts.
(function () {
  try {
    var mode = localStorage.getItem("t3-theme") || "auto";
    var root = document.documentElement;
    root.classList.remove("t3-dark", "t3-light");
    if (mode === "dark") root.classList.add("t3-dark");
    if (mode === "light") root.classList.add("t3-light");
    if (localStorage.getItem("t3-rail") === "collapsed") root.classList.add("t3-rail-collapsed");
  } catch (e) {}
})();
