// Pause/resume control for the dashboard's Live card.
//
// The card renders paused and carries no `every` trigger, so opening the dashboard never
// polls `/live` (and never touches the camera). Resuming requests a fresh frame immediately
// and then once every 15 s; pausing clears the timer. The interval lives here rather than in
// `hx-trigger` because the button has to be able to stop it.
(function () {
  "use strict";

  var INTERVAL_MS = 15000;
  var running = false;
  var timer = null;
  var inFlight = false;

  function card() {
    return document.getElementById("live-view");
  }

  function render() {
    var el = card();
    if (el) el.setAttribute("data-live-state", running ? "running" : "paused");

    var states = document.querySelectorAll("[data-live-status]");
    for (var i = 0; i < states.length; i++) {
      states[i].textContent = running ? "Live" : "Paused";
    }

    var buttons = document.querySelectorAll("[data-live-toggle]");
    for (var j = 0; j < buttons.length; j++) {
      buttons[j].textContent = running ? "Pause" : "Resume";
      buttons[j].setAttribute(
        "aria-label",
        running ? "Pause live view" : "Resume live view"
      );
    }
  }

  function schedule() {
    clearTimeout(timer);
    timer = setTimeout(poll, INTERVAL_MS);
  }

  function poll() {
    if (!running || inFlight) return;

    var el = card();
    if (!el || typeof htmx === "undefined") return;

    inFlight = true;
    function done() {
      inFlight = false;
      if (running) schedule();
    }

    var result;
    try {
      result = htmx.ajax("GET", el.getAttribute("hx-get") || "/live", {
        target: el,
        swap: "outerHTML"
      });
    } catch (err) {
      done();
      return;
    }

    if (result && typeof result.then === "function") {
      result.then(done, done);
    } else {
      done();
    }
  }

  function setRunning(next) {
    running = next;
    if (running) {
      poll();
    } else {
      clearTimeout(timer);
      timer = null;
    }
    render();
  }

  function init() {
    render();

    document.addEventListener("click", function (event) {
      var target = event.target;
      if (!target || typeof target.closest !== "function") return;
      if (!target.closest("[data-live-toggle]")) return;
      event.preventDefault();
      setRunning(!running);
    });

    // A poll replaces `#live-view`, including its status and button: put the current
    // run state back on the fresh fragment as soon as htmx swaps it in.
    document.body.addEventListener("htmx:afterSwap", render);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
