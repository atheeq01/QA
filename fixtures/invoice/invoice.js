(function () {
  "use strict";

  var INVOICE_ID = "INV-QA-004";
  var CURRENCY = "USD";
  var LINE_COUNT = 48;
  var LINE_QTY = 1;
  var LINE_AMOUNT_MINOR = 100;
  var SUPPORTED_MODES = {
    good: true,
    first_page: true,
    duplicate: true,
    clipped: true,
    wrong_total: true,
    alternative: true,
    range: true,
    boundary_11: true,
    boundary_12: true,
    boundary_13: true,
    cancel: true,
    corrupt: true
  };

  function padLineNumber(num) {
    var s = String(num);
    while (s.length < 3) {
      s = "0" + s;
    }
    return "L" + s;
  }

  function buildAllLines() {
    var lines = [];
    for (var i = 1; i <= LINE_COUNT; i += 1) {
      lines.push({
        code: padLineNumber(i),
        qty: LINE_QTY,
        amount: LINE_AMOUNT_MINOR
      });
    }
    return lines;
  }

  function chunkLines(lines, perPage) {
    var pages = [];
    for (var i = 0; i < lines.length; i += perPage) {
      pages.push(lines.slice(i, i + perPage));
    }
    return pages;
  }

  function buildModePlan(mode) {
    var allLines = buildAllLines();
    var pages;

    if (mode === "good" || mode === "cancel" || mode === "corrupt") {
      pages = chunkLines(allLines, 12);
      return {
        pages: pages,
        pageLabels: ["PAGE 1 OF 4", "PAGE 2 OF 4", "PAGE 3 OF 4", "PAGE 4 OF 4"],
        totalText: "TOTAL USD 4800",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "first_page") {
      return {
        pages: [allLines.slice(0, 12)],
        pageLabels: ["PAGE 1 OF 4"],
        totalText: null,
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "duplicate") {
      var p1 = allLines.slice(0, 12);
      var p2 = allLines.slice(12, 24);
      var p4 = allLines.slice(36, 48);
      return {
        pages: [p1, p2, p2.slice(), p4],
        pageLabels: ["PAGE 1 OF 4", "PAGE 2 OF 4", "PAGE 3 OF 4", "PAGE 4 OF 4"],
        totalText: "TOTAL USD 4800",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "clipped") {
      pages = chunkLines(allLines, 12);
      return {
        pages: pages,
        pageLabels: ["PAGE 1 OF 4", "PAGE 2 OF 4", "PAGE 3 OF 4", "PAGE 4 OF 4"],
        totalText: "TOTAL USD 4800",
        clippedTotal: true,
        alternativeGeometry: false
      };
    }

    if (mode === "wrong_total") {
      pages = chunkLines(allLines, 12);
      return {
        pages: pages,
        pageLabels: ["PAGE 1 OF 4", "PAGE 2 OF 4", "PAGE 3 OF 4", "PAGE 4 OF 4"],
        totalText: "TOTAL USD 4799",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "alternative") {
      pages = chunkLines(allLines, 8);
      var labels = [];
      for (var i = 0; i < pages.length; i += 1) {
        labels.push("PAGE " + (i + 1) + " OF " + pages.length);
      }
      return {
        pages: pages,
        pageLabels: labels,
        totalText: "TOTAL USD 4800",
        clippedTotal: false,
        alternativeGeometry: true
      };
    }

    if (mode === "range") {
      return {
        pages: [allLines.slice(12, 24)],
        pageLabels: ["PAGE 2 OF 4"],
        totalText: null,
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "boundary_11") {
      return {
        pages: [allLines.slice(0, 11)],
        pageLabels: ["PAGE 1 OF 1"],
        totalText: "TOTAL USD 1100",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "boundary_12") {
      return {
        pages: [allLines.slice(0, 12)],
        pageLabels: ["PAGE 1 OF 1"],
        totalText: "TOTAL USD 1200",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    if (mode === "boundary_13") {
      return {
        pages: [allLines.slice(0, 12), allLines.slice(12, 13)],
        pageLabels: ["PAGE 1 OF 2", "PAGE 2 OF 2"],
        totalText: "TOTAL USD 1300",
        clippedTotal: false,
        alternativeGeometry: false
      };
    }

    throw new Error("Unsupported mode: " + mode);
  }

  function applyPageGeometry(alternativeGeometry) {
    var existing = document.getElementById("dynamic-page-geometry");
    if (existing) {
      existing.parentNode.removeChild(existing);
    }
    if (!alternativeGeometry) {
      return;
    }
    var style = document.createElement("style");
    style.id = "dynamic-page-geometry";
    style.textContent = "@page { size: Letter landscape; margin: 12mm; }";
    document.head.appendChild(style);
  }

  function createTextEl(tag, className, text) {
    var el = document.createElement(tag);
    if (className) {
      el.className = className;
    }
    el.textContent = text;
    return el;
  }

  function renderInvoice(config, plan) {
    var root = document.getElementById("invoice-root");
    root.innerHTML = "";
    applyPageGeometry(plan.alternativeGeometry);

    for (var p = 0; p < plan.pages.length; p += 1) {
      var pageEl = document.createElement("section");
      pageEl.className = plan.alternativeGeometry
        ? "invoice-page geometry-alternative"
        : "invoice-page";
      pageEl.setAttribute("data-page-index", String(p + 1));

      var headerEl = document.createElement("div");
      headerEl.className = "page-header";
      headerEl.appendChild(createTextEl("div", "page-header-row", "INVOICE " + INVOICE_ID));
      headerEl.appendChild(createTextEl("div", "page-header-row", "TRANSACTION " + config.transaction));
      headerEl.appendChild(createTextEl("div", "page-header-row", "BUILD " + config.build));
      headerEl.appendChild(createTextEl("div", "page-header-row", "CURRENCY " + CURRENCY));
      headerEl.appendChild(createTextEl("div", "page-header-row", plan.pageLabels[p]));
      pageEl.appendChild(headerEl);

      var linesEl = document.createElement("div");
      linesEl.className = "page-lines";
      var pageLines = plan.pages[p];
      for (var i = 0; i < pageLines.length; i += 1) {
        var line = pageLines[i];
        linesEl.appendChild(
          createTextEl(
            "div",
            "invoice-line",
            line.code + " " + line.qty + " " + line.amount
          )
        );
      }
      pageEl.appendChild(linesEl);

      var isLastPage = p === plan.pages.length - 1;
      if (isLastPage && plan.totalText !== null) {
        var footerEl = document.createElement("div");
        footerEl.className = "page-footer";
        var totalWrap = document.createElement("div");
        totalWrap.className = "invoice-total-wrap";
        totalWrap.appendChild(createTextEl("div", "invoice-total", plan.totalText));
        if (plan.clippedTotal) {
          var overlay = document.createElement("div");
          overlay.className = "invoice-total-overlay";
          overlay.setAttribute("aria-hidden", "true");
          totalWrap.appendChild(overlay);
        }
        footerEl.appendChild(totalWrap);
        pageEl.appendChild(footerEl);
      }

      root.appendChild(pageEl);
    }
  }

  function setupCorruptDownload() {
    var panel = document.querySelector('[data-testid="corrupt-panel"]');
    var link = document.querySelector('[data-testid="corrupt-download"]');
    link.setAttribute("href", "/corrupt.pdf");
    panel.hidden = false;
  }

  function wirePrintControls(mode, identityText) {
    var printBtn = document.querySelector('[data-testid="invoice-print"]');
    var confirmDialog = document.querySelector('[data-testid="print-confirmation"]');
    var confirmIdentity = document.querySelector('[data-testid="confirm-identity"]');
    var cancelBtn = document.querySelector('[data-testid="invoice-print-cancel"]');
    var confirmBtn = document.querySelector('[data-testid="invoice-print-confirm"]');
    var statusBadge = document.querySelector('[data-testid="print-status"]');

    confirmIdentity.textContent = identityText;

    printBtn.addEventListener("click", function () {
      if (mode === "corrupt") {
        document.querySelector('[data-testid="corrupt-download"]').click();
        return;
      }
      if (mode === "cancel") {
        statusBadge.hidden = true;
        confirmDialog.hidden = false;
        return;
      }
      // Complete the button event before the browser enters its modal print loop.
      window.setTimeout(function () { window.print(); }, 120);
    });

    cancelBtn.addEventListener("click", function () {
      confirmDialog.hidden = true;
      statusBadge.textContent = "cancelled";
      statusBadge.hidden = false;
    });

    confirmBtn.addEventListener("click", function () {
      confirmDialog.hidden = true;
      window.setTimeout(function () { window.print(); }, 120);
    });

    printBtn.disabled = false;
  }

  function markReady() {
    var actions = document.querySelector(".toolbar-actions");
    var existing = document.querySelector('[data-testid="app-ready"]');
    if (!existing) {
      var readyEl = document.createElement("span");
      readyEl.className = "ready-indicator";
      readyEl.setAttribute("data-testid", "app-ready");
      readyEl.textContent = "READY";
      actions.insertBefore(readyEl, actions.firstChild);
    }
  }

  function showError(message) {
    var errorEl = document.querySelector('[data-testid="app-error"]');
    errorEl.textContent = "Configuration error: " + message;
    errorEl.hidden = false;
  }

  function validateConfig(raw) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
      throw new Error("config.json must be a JSON object");
    }
    if (typeof raw.mode !== "string" || !SUPPORTED_MODES[raw.mode]) {
      throw new Error("invalid or unsupported mode");
    }
    if (typeof raw.transaction !== "string" || raw.transaction.trim() === "") {
      throw new Error("transaction must be a non-empty string");
    }
    if (typeof raw.build !== "string" || raw.build.trim() === "") {
      throw new Error("build must be a non-empty string");
    }
    return {
      mode: raw.mode,
      transaction: raw.transaction.trim(),
      build: raw.build.trim()
    };
  }

  function init() {
    fetch("/config.json", { cache: "no-store" })
      .then(function (response) {
        if (!response.ok) {
          throw new Error("HTTP " + response.status + " fetching /config.json");
        }
        return response.json();
      })
      .then(function (rawConfig) {
        var config = validateConfig(rawConfig);
        var identityText = INVOICE_ID + " " + config.transaction + " " + config.build;
        var identityEl = document.querySelector('[data-testid="invoice-identity"]');
        identityEl.textContent = identityText;

        var plan = buildModePlan(config.mode);
        renderInvoice(config, plan);
        wirePrintControls(config.mode, identityText);

        if (config.mode === "corrupt") {
          setupCorruptDownload();
        }

        markReady();
      })
      .catch(function (err) {
        showError(err && err.message ? err.message : "unknown error");
      });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
