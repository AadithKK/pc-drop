(function () {
  "use strict";

  var root = document.documentElement;
  var reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Theme toggle (honours prefers-color-scheme by default)
  var themeBtn = document.getElementById("themeToggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", function () {
      var current = root.getAttribute("data-theme");
      var prefersDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
      var next = current ? (current === "dark" ? "light" : "dark") : (prefersDark ? "light" : "dark");
      root.setAttribute("data-theme", next);
    });
  }

  // Hero real-screenshot switcher
  var heroShot = document.getElementById("heroShot");
  var shotButtons = document.querySelectorAll(".shot-switcher button");
  shotButtons.forEach(function (btn) {
    btn.addEventListener("click", function () {
      shotButtons.forEach(function (b) { b.setAttribute("aria-selected", "false"); });
      btn.setAttribute("aria-selected", "true");
      if (!heroShot) return;
      var src = btn.getAttribute("data-shot");
      var alt = btn.getAttribute("data-alt");
      if (reducedMotion) {
        heroShot.src = src;
        heroShot.alt = alt;
        return;
      }
      heroShot.classList.add("is-bouncing");
      window.setTimeout(function () {
        heroShot.src = src;
        heroShot.alt = alt;
        heroShot.classList.remove("is-bouncing");
      }, 130);
    });
  });

  // Scroll-driven & interactive demo for AirDrop and Fast send
  var mode = "airdrop";
  var activeStep = 0;
  var modeTabs = document.querySelectorAll(".mode-tabs button");
  var stepItems = Array.prototype.slice.call(document.querySelectorAll(".demo-step"));
  var stageScene = document.getElementById("stageScene");
  var stageModeBadge = document.getElementById("stageModeBadge");
  var stageStepLabel = document.getElementById("stageStepLabel");
  var stageProgress = document.getElementById("stageProgress");
  var prevBtn = document.getElementById("prevStep");
  var nextBtn = document.getElementById("nextStep");

  var qrSvg =
    '<svg class="qr-grid" viewBox="0 0 21 21" aria-label="Sample local QR code" role="img">' +
    '<rect width="21" height="21" fill="#fff"/>' +
    '<path fill="#0c1320" d="M1 1h7v7H1zM2 2v5h5V2zM3 3h3v3H3zM13 1h7v7h-7zM14 2v5h5V2zM15 3h3v3h-3zM1 13h7v7H1zM2 14v5h5v-5zM3 15h3v3H3z' +
    'M9 2h2v2H9zM10 5h2v2h-2zM9 9h3v2H9zM13 10h2v2h-2zM16 9h3v2h-3zM10 13h2v3h-2zM13 14h3v2h-3zM17 13h2v4h-2zM12 17h4v2h-4zM18 18h2v2h-2z"/>' +
    "</svg>";

  function renderStage() {
    if (!stageScene) return;

    stageModeBadge.textContent = mode === "airdrop"
      ? "AirDrop · Intel Wireless-AC 3168"
      : "Fast send · Home Wi-Fi (port 8772)";
    stageStepLabel.textContent = "Step " + (activeStep + 1) + " of 4";
    stageProgress.style.width = ((activeStep + 1) * 25) + "%";

    stepItems.forEach(function (el, idx) {
      el.classList.toggle("is-active", idx === activeStep);
      var h = el.querySelector("h3");
      var p = el.querySelector("p");
      if (h) h.textContent = h.getAttribute("data-" + mode);
      if (p) p.textContent = p.getAttribute("data-" + mode);
    });

    var html = "";
    if (mode === "airdrop") {
      if (activeStep === 0) {
        html =
          '<div class="mock-card">' +
          '<strong>Phone Share Sheet</strong>' +
          '<div class="mock-row"><span>1 Photo · 2.4 MB</span><span class="mock-pill">AirDrop</span></div>' +
          '<div class="mock-row"><span>Nearby receiver</span><strong>This Windows PC</strong></div>' +
          "</div>" +
          '<p class="stage-caption">Set AirDrop to Everyone for 10 Minutes, then tap this PC.</p>';
      } else if (activeStep === 1) {
        html =
          '<img class="stage-real-img" style="max-width:340px;border:0;box-shadow:none;" src="assets/popup-1-clean.png" alt="Real PC Drop liquid-glass ask pop-up">' +
          '<p class="stage-caption">Real app screenshot: click <strong>Always accept</strong> to trust this device\'s key.</p>';
      } else if (activeStep === 2) {
        html =
          '<img class="stage-real-img" style="max-width:340px;border:0;box-shadow:none;" src="assets/popup-2-clean.png" alt="Real PC Drop liquid-glass progress pop-up">' +
          '<p class="stage-caption">Real app screenshot: 2.4 MB took ~15 s over 2.4 GHz on Intel 3168. Click the ring to stop.</p>';
      } else {
        html =
          '<img class="stage-real-img" style="max-width:340px;border:0;box-shadow:none;" src="assets/popup-3-clean.png" alt="Real PC Drop liquid-glass saved pop-up">' +
          '<p class="stage-caption">Real app screenshot: saved to <code>Downloads\\AirDrop</code> and opened automatically.</p>';
      }
    } else {
      if (activeStep === 0) {
        html =
          '<div class="mock-card">' +
          '<strong>PC Drop Tray Menu</strong>' +
          '<div class="mock-row"><span>Received files</span><span>Folder</span></div>' +
          '<div class="mock-row"><span>Fast send over home Wi-Fi</span><span class="mock-pill">On</span></div>' +
          '<div class="mock-row"><span>Local firewall rule</span><span>Port 8772 · Private</span></div>' +
          "</div>" +
          '<p class="stage-caption">Works on any 64-bit Windows 10 (2004+) or Windows 11 PC.</p>';
      } else if (activeStep === 1) {
        html =
          '<div class="mock-card" style="text-align:center">' +
          '<strong>Scan once with iPhone Camera</strong>' +
          qrSvg +
          '<p class="stage-caption">URL contains a local key; click <strong>Forget my devices</strong> anytime to rotate it.</p>' +
          "</div>";
      } else if (activeStep === 2) {
        html =
          '<div class="mock-card">' +
          '<strong>Fast send over local Wi-Fi</strong>' +
          '<div class="mock-row"><span>3 items selected</span><span class="mock-pill">~3 seconds</span></div>' +
          '<div class="mock-row"><span>Route</span><span>Direct local subnet</span></div>' +
          "</div>" +
          '<p class="stage-caption">Measured on one PC: 3 items arrived in about 3 seconds over home Wi-Fi.</p>';
      } else {
        html =
          '<img class="stage-real-img" style="max-width:340px;border:0;box-shadow:none;" src="assets/popup-3-clean.png" alt="Real PC Drop saved pop-up">' +
          '<p class="stage-caption">Lands in <code>Downloads\\AirDrop</code> and opens automatically (up to 15 items at once).</p>';
      }
    }

    // Re-trigger spring animation cleanly
    stageScene.style.animation = "none";
    stageScene.innerHTML = html;
    if (!reducedMotion) {
      void stageScene.offsetWidth;
      stageScene.style.animation = "";
    }
  }

  modeTabs.forEach(function (tab) {
    tab.addEventListener("click", function () {
      mode = tab.getAttribute("data-mode");
      modeTabs.forEach(function (t) {
        t.setAttribute("aria-selected", t === tab ? "true" : "false");
      });
      renderStage();
    });
  });

  stepItems.forEach(function (item, idx) {
    item.addEventListener("click", function () {
      activeStep = idx;
      renderStage();
    });
    item.addEventListener("keydown", function (e) {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        activeStep = idx;
        renderStage();
      }
    });
  });

  if (prevBtn) {
    prevBtn.addEventListener("click", function () {
      activeStep = (activeStep + 3) % 4;
      renderStage();
    });
  }
  if (nextBtn) {
    nextBtn.addEventListener("click", function () {
      activeStep = (activeStep + 1) % 4;
      renderStage();
    });
  }

  // Scroll-driven step activation via IntersectionObserver
  if ("IntersectionObserver" in window && stepItems.length) {
    var io = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) {
          var idx = parseInt(entry.target.getAttribute("data-step"), 10);
          if (!isNaN(idx) && idx !== activeStep) {
            activeStep = idx;
            renderStage();
          }
        }
      });
    }, { rootMargin: "-38% 0px -45% 0px", threshold: 0.1 });

    stepItems.forEach(function (item) { io.observe(item); });
  }

  renderStage();
})();
