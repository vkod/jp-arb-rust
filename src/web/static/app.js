const EXCHANGES = [
  { id: "binance_japan", name: "Binance Japan", short: "Binance JP" },
  { id: "gmo_coin", name: "GMO Coin", short: "GMO Coin" },
  { id: "bitbank", name: "bitbank", short: "bitbank" },
  { id: "coincheck", name: "Coincheck", short: "Coincheck" },
];
const PAIRS = ["BTC/JPY", "ETH/JPY", "SOL/JPY", "XRP/JPY", "DOGE/JPY", "ADA/JPY", "LINK/JPY", "AVAX/JPY", "LTC/JPY", "SUI/JPY"];
const PX_DIGITS = {
  "XRP/JPY": 3, "DOGE/JPY": 3, "ADA/JPY": 3, "SUI/JPY": 3, "AVAX/JPY": 3,
  "LINK/JPY": 1, "LTC/JPY": 1,
};
const FEE_HINT = {
  binance_japan: "taker 0.10%",
  gmo_coin: "taker 0.05%",
  bitbank: "taker 0.10–0.12%",
  coincheck: "taker 0%",
};
const LANG_KEY = "m3_ui_lang";

let selectedPair = "ETH/JPY";
let feeMode = "TakerTaker";
let lastState = null;
let settingsOpen = false;
let settingsDirty = false;
let draftFeeMode = "TakerTaker";
let toastTimer = null;
let blotter = "paper";
let haltDismissed = false;
let dashWsState = "connecting";
let uiLang = "en";

const LIMITS = {
  trade_size_jpy: [100, 10000000],
  min_trade_jpy: [100, 10000000],
  min_net_bps: [-100, 1000],
  cooldown_ms: [0, 600000],
  stale_secs: [1, 300],
  start_jpy_per_exchange: [0, 100000000],
  start_coin_jpy_per_exchange: [0, 100000000],
  max_trade_jpy: [100, 5000000],
  max_consecutive_errors: [1, 20],
  rebalance_skew_bps: [0, 50],
  book_age_buffer_bps_per_100ms: [0, 20],
  daily_max_loss_jpy: [10, 100000000],
};

function $(id) { return document.getElementById(id); }

function t(key, vars) {
  return window.M3_I18N.t(uiLang, key, vars);
}
function locBackend(text) {
  return window.M3_I18N.localizeBackend(uiLang, text);
}
function numLocale() {
  return uiLang === "ja" ? "ja-JP" : "en-US";
}

function queryLang() {
  const q = (new URLSearchParams(location.search).get("lang") || "").toLowerCase();
  if (q === "ja" || q.startsWith("ja-")) return "ja";
  if (q === "en" || q.startsWith("en-")) return "en";
  return null;
}
function storedLang() {
  try {
    const v = localStorage.getItem(LANG_KEY);
    if (v === "ja" || v === "en") return v;
  } catch (_) {}
  return null;
}
function detectBrowserLang() {
  const firstLang = (Array.isArray(navigator.languages) && navigator.languages.length > 0 ? navigator.languages[0] : navigator.language || "en").toLowerCase();
  return (firstLang === "ja" || firstLang.startsWith("ja-")) ? "ja" : "en";
}
function resolveUiLang() {
  return queryLang() || storedLang() || detectBrowserLang();
}

function applyStaticI18n() {
  document.documentElement.lang = uiLang;
  document.documentElement.setAttribute("data-ui-lang", uiLang);
  document.title = t("docTitle");
  document.querySelectorAll("[data-i18n]").forEach(el => {
    el.textContent = t(el.getAttribute("data-i18n"));
  });
  document.querySelectorAll("[data-i18n-html]").forEach(el => {
    el.innerHTML = t(el.getAttribute("data-i18n-html"));
  });
  document.querySelectorAll("[data-i18n-placeholder]").forEach(el => {
    el.setAttribute("placeholder", t(el.getAttribute("data-i18n-placeholder")));
  });
  document.querySelectorAll("[data-i18n-aria]").forEach(el => {
    el.setAttribute("aria-label", t(el.getAttribute("data-i18n-aria")));
  });
  document.querySelectorAll("#fee-tabs .tab, #settings-fee-tabs .tab").forEach(btn => {
    if (btn.dataset.mode === "TakerTaker") {
      btn.title = uiLang === "ja" ? "Taker-Taker（成行×成行）" : "Taker-Taker";
    } else if (btn.dataset.mode === "MakerTaker") {
      btn.title = uiLang === "ja" ? "Maker-Taker（指値×成行）" : "Maker-Taker";
    }
  });
  const matrixTag = $("matrix-tag");
  if (matrixTag) matrixTag.title = t("vwapHint");
  document.querySelectorAll("#lang-toggle .lang-btn").forEach(btn => {
    btn.classList.toggle("on", btn.dataset.lang === uiLang);
  });
  $("dash-ws").textContent = t(
    dashWsState === "live" ? "dashLive" : dashWsState === "reconnecting" ? "dashReconnect" : "dashConnecting"
  );
  if (!lastState) {
    $("mode-label").textContent = window.M3_I18N.localizeMode(uiLang, "PAPER MODE · LIVE FEEDS");
    $("kpi-best-sub").textContent = t("waitingBooks");
    $("kpi-pnl-sub").textContent = t("simulatedFills");
    $("kpi-lat-sub").textContent = t("latencyHint");
    $("books-title").textContent = t("booksTitle");
    $("matrix-tag").textContent = t("matrixTag");
    $("pause-btn").textContent = t("pausePaper");
    $("drawer-pause-btn").textContent = t("pausePaper");
    $("pause-banner-title").textContent = t("paperPaused");
    $("pause-banner-reason").textContent = t("operatorKill");
    $("halt-title").textContent = t("liveHalted");
    $("blotter-badge").textContent = t("badgePaper");
    $("toast").textContent = t("savedActive");
    $("ws-stat").textContent = t("wsConnected", { n: 0, total: 4 });
  }
}

function setUiLang(lang, persist) {
  uiLang = lang === "ja" ? "ja" : "en";
  if (persist) {
    try { localStorage.setItem(LANG_KEY, uiLang); } catch (_) {}
  }
  applyStaticI18n();
  renderTabs();
  if (lastState) render(lastState);
  else {
    $("kpi-best-sub").textContent = t("waitingBooks");
    $("kpi-pnl-sub").textContent = t("simulatedFills");
    $("books-title").textContent = t("booksTitle");
    $("matrix-tag").textContent = t("matrixTag");
    $("pause-btn").textContent = t("pausePaper");
    $("drawer-pause-btn").textContent = t("pausePaper");
  }
}

function fmtPct(n) {
  if (n === null || n === undefined || Number.isNaN(n)) return "—";
  const sign = n > 0 ? "+" : n < 0 ? "−" : "";
  return sign + Math.abs(n).toFixed(3) + "%";
}
function fmtYen(n, digits = 0) {
  if (n === null || n === undefined || Number.isNaN(n)) return "—";
  const sign = n > 0 ? "+" : n < 0 ? "−" : "";
  const abs = Math.abs(n);
  return (n < 0 || n > 0 && digits === 0 && sign === "+" ? sign : (n < 0 ? "−" : "")) +
    "¥" + abs.toLocaleString(numLocale(), { maximumFractionDigits: digits, minimumFractionDigits: digits });
}
function fmtYenPlain(n) {
  if (n === null || n === undefined || Number.isNaN(n)) return "—";
  return "¥" + Math.round(n).toLocaleString(numLocale());
}
function fmtPx(n, pair) {
  if (n === null || n === undefined) return "—";
  const digits = PX_DIGITS[pair] ?? 0;
  return "¥" + Number(n).toLocaleString(numLocale(), { maximumFractionDigits: digits, minimumFractionDigits: digits });
}
function fmtUptime(secs) {
  const s = Math.max(0, secs | 0);
  const hh = String(Math.floor(s / 3600)).padStart(2, "0");
  const mm = String(Math.floor((s % 3600) / 60)).padStart(2, "0");
  const ss = String(s % 60).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}
function fmtTime(iso) {
  const d = new Date(iso);
  return d.toLocaleTimeString(uiLang === "ja" ? "ja-JP" : "en-GB", { hour12: false, timeZone: "Asia/Tokyo" });
}
function localizeClock(clock) {
  if (!clock || clock === "—") return clock || "—";
  if (uiLang !== "ja") return clock;
  const days = { Sun: "日", Mon: "月", Tue: "火", Wed: "水", Thu: "木", Fri: "金", Sat: "土" };
  const months = { Jan: "1", Feb: "2", Mar: "3", Apr: "4", May: "5", Jun: "6", Jul: "7", Aug: "8", Sep: "9", Oct: "10", Nov: "11", Dec: "12" };
  return String(clock).replace(
    /^(Sun|Mon|Tue|Wed|Thu|Fri|Sat) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (\d+), (\d+)/,
    (_, d, m, day, year) => `${year}年${months[m]}月${day}日(${days[d]})`
  );
}
function netClass(net) {
  if (net > 0) return "pos";
  if (net >= -0.05) return "watch";
  return "neg";
}
function exchangeName(id) {
  return (EXCHANGES.find(e => e.id === id) || {}).name || id;
}

function renderTabs() {
  $("pair-tabs").innerHTML = PAIRS.map(p => {
    const short = p.split("/")[0];
    const on = p === selectedPair ? " on" : "";
    return `<button class="tab${on}" data-pair="${p}" type="button">${short}</button>`;
  }).join("");
}

function bookFor(state, pair, exId) {
  return (state.books || []).find(b => b.pair === pair && b.top.exchange === exId);
}

function oppFor(state, pair, buy, sell) {
  return (state.opportunities || []).find(o =>
    o.pair === pair && o.buy_exchange === buy && o.sell_exchange === sell
  );
}

function renderMatrix(state) {
  const pair = selectedPair;
  let html = `<tr><th class="rh">${t("matrixCorner")}</th>`;
  for (const ex of EXCHANGES) html += `<th>${ex.name}</th>`;
  html += `</tr>`;
  for (const buy of EXCHANGES) {
    const q = bookFor(state, pair, buy.id);
    const ask = q && q.top.ask != null ? fmtPx(q.top.ask, pair) : "—";
    html += `<tr><td class="rh">${buy.name}<small>${t("askShort", { px: ask })}</small></td>`;
    for (const sell of EXCHANGES) {
      if (buy.id === sell.id) {
        html += `<td><div class="cell self">—</div></td>`;
        continue;
      }
      const opp = oppFor(state, pair, buy.id, sell.id);
      if (!opp) {
        html += `<td><div class="cell self">—</div></td>`;
        continue;
      }
      const cls = netClass(opp.net_pct);
      const sized = opp.dynamically_sized ? `<div class="g mono">${t("dynClip", { size: Math.round(opp.effective_trade_size_jpy || opp.trade_size_jpy).toLocaleString(numLocale()) })}</div>` : "";
      html += `<td><div class="cell ${cls}"><div class="n mono">${fmtPct(opp.net_pct)}</div><div class="g mono">${t("grossShort", { pct: fmtPct(opp.gross_pct) })}</div>${sized}</div></td>`;
    }
    html += `</tr>`;
  }
  $("matrix").innerHTML = html;
  $("books-title").textContent = t("booksTitlePair", { pair });
  $("matrix-tag").textContent = t("matrixTagLive", {
    fees: feeMode === "MakerTaker" ? t("feeMakerWord") : t("feeTakerWord"),
    size: Math.round(state.trade_size_jpy).toLocaleString(numLocale()),
  });
  $("matrix-tag").title = t("vwapHint");

  const best = (state.opportunities || []).filter(o => o.pair === pair && o.depth_ok)
    .sort((a, b) => b.net_pct - a.net_pct)[0];
  $("books").innerHTML = EXCHANGES.map(ex => {
    const q = bookFor(state, pair, ex.id);
    let label = ex.name;
    let hot = "";
    if (best && best.buy_exchange === ex.id) { label += " · " + t("buyHere"); hot = " hot"; }
    if (best && best.sell_exchange === ex.id) { label += " · " + t("sellHere"); hot = " hot"; }
    const bid = q ? fmtPx(q.top.bid, pair) : "—";
    const ask = q ? fmtPx(q.top.ask, pair) : "—";
    return `<div class="bk${hot}"><div class="ex">${label}</div>
      <div class="row"><span>${t("bid")}</span><b class="mono">${bid}</b></div>
      <div class="row"><span>${t("ask")}</span><b class="mono">${ask}</b></div></div>`;
  }).join("");
}

function renderPortfolio(state) {
  const p = state.portfolio || {};
  $("eq-total").textContent = fmtYenPlain(p.equity_jpy);
  const start = p.start_equity_jpy || 1;
  const marked = (p.equity_jpy || 0) - start;
  const pct = (marked / start) * 100;
  const delta = $("eq-delta");
  delta.textContent = `${marked >= 0 ? "+" : "−"}¥${Math.abs(Math.round(marked)).toLocaleString(numLocale())} (${marked >= 0 ? "+" : "−"}${Math.abs(pct).toFixed(2)}%)`;
  delta.style.color = marked >= 0 ? "#34D399" : "#FB7185";

  $("portfolio-rows").innerHTML = (p.exchanges || []).map(ex => {
    const jpy = ex.jpy || 0;
    const coins = ex.coins || [];
    const btc = coins.find(c => c.asset === "BTC");
    const btcVal = btc ? btc.qty * btc.mark_jpy : 0;
    const altVal = coins.filter(c => c.asset !== "BTC").reduce((s, c) => s + c.qty * c.mark_jpy, 0);
    const total = Math.max(1, jpy + btcVal + altVal);
    const topCoin = coins.slice().sort((a, b) => (b.qty * b.mark_jpy) - (a.qty * a.mark_jpy))[0];
    const warn = ex.needs_rebalance ? ` <span class="warn">${t("rebalance")}</span>` : "";
    const feeLabel = window.M3_I18N.localizeFeeHint(
      uiLang,
      feeMode === "MakerTaker" ? "maker-taker" : (FEE_HINT[ex.exchange] || "")
    );
    const coinTxt = topCoin
      ? `${topCoin.qty.toFixed(topCoin.asset === "DOGE" || topCoin.asset === "XRP" ? 0 : 3)} ${topCoin.asset}`
      : "";
    return `<div class="exrow">
      <div class="nm">${exchangeName(ex.exchange)}<small>${feeLabel}${warn}</small></div>
      <div class="stack">
        <span style="width:${(jpy / total) * 100}%;background:#6366F1"></span>
        <span style="width:${(btcVal / total) * 100}%;background:#F59E0B"></span>
        <span style="width:${(altVal / total) * 100}%;background:#22D3EE"></span>
      </div>
      <div class="amt mono">${fmtYenPlain(ex.equity_jpy)}<small>${fmtYenPlain(jpy)} JPY · ${coinTxt}</small></div>
    </div>`;
  }).join("");
}

function logSizeTitle(row) {
  if (row.qty == null || !Number.isFinite(Number(row.qty))) return "";
  const asset = String(row.pair || "").split("/")[0] || "";
  const digits = asset === "DOGE" || asset === "XRP" ? 0 : asset === "BTC" ? 5 : 2;
  const qty = Number(row.qty).toFixed(digits);
  const key = row.dynamically_sized ? "sizeDynTitle" : "sizeQtyTitle";
  return t(key, { qty, asset });
}

function renderLog(state) {
  const rows = state.log || [];
  $("log-body").innerHTML = rows.map(r => {
    const cls = netClass(r.net_pct);
    let badge = "watch";
    let label = window.M3_I18N.localizeLogResult(uiLang, r.result);
    if (r.result === "PAPER FILL") {
      badge = "pos";
      const pnl = r.pnl_jpy || 0;
      label = `${t("resultPaperFill")} ${pnl >= 0 ? "+" : "−"}¥${Math.abs(Math.round(pnl)).toLocaleString(numLocale())}`;
    } else if (r.result === "BELOW FEES") {
      badge = "skip";
    } else if (String(r.result || "").startsWith("LIVE ")) {
      badge = r.result === "LIVE FILLED" ? "pos" : r.result === "LIVE UNHEDGED_LEG" ? "unhedged" : "skip";
    }
    const size = r.size_jpy == null ? "—" : fmtYenPlain(r.size_jpy);
    const title = logSizeTitle(r);
    const titleAttr = title ? ` title="${title.replace(/"/g, "&quot;")}"` : "";
    return `<tr>
      <td class="mono">${fmtTime(r.ts)}</td>
      <td>${r.pair}</td>
      <td>${r.route}</td>
      <td class="r mono size"${titleAttr}>${size}</td>
      <td class="r mono ${cls}">${fmtPct(r.net_pct)}</td>
      <td class="r"><span class="badge ${badge}">${label}</span></td>
    </tr>`;
  }).join("") || `<tr><td colspan="6" style="color:#64748B">${t("waitingScan")}</td></tr>`;
}

function renderHealth(state) {
  const h = state.health || {};
  $("mode-label").textContent = window.M3_I18N.localizeMode(uiLang, h.mode || "PAPER MODE · LIVE FEEDS");
  $("clock").textContent = localizeClock(state.clock_jst || "—");
  $("uptime").textContent = fmtUptime(h.uptime_secs || 0);
  $("kpi-feeds").textContent = `${h.connected_feeds || 0} / ${h.total_feeds || 4}`;
  $("kpi-lat").textContent = `${h.decision_latency_ms || 0} ms`;
  $("kpi-lat-sub").textContent = t("kpiLatSub", {
    p99: h.decision_latency_p99_ms || 0,
    tps: Math.round(h.ticks_per_sec || 0),
  });

  const best = state.best;
  if (best) {
    $("kpi-best").textContent = fmtPct(best.net_pct);
    $("kpi-best-sub").innerHTML = t("kpiBestSub", {
      pair: best.pair,
      buy: exchangeName(best.buy_exchange),
      sell: exchangeName(best.sell_exchange),
      gross: fmtPct(best.gross_pct),
    });
  } else {
    $("kpi-best").textContent = "—";
    $("kpi-best-sub").textContent = t("waitingBooks");
  }

  const p = state.portfolio || {};
  const daily = state.daily_realized_pnl_jpy;
  const pnl = (daily === null || daily === undefined) ? (p.realized_pnl_jpy || 0) : daily;
  $("kpi-pnl").textContent = `${pnl >= 0 ? "+" : "−"}¥${Math.abs(Math.round(pnl)).toLocaleString(numLocale())}`;
  const fills = p.fill_count || 0;
  const wins = p.win_count || 0;
  $("kpi-pnl-sub").textContent = t("kpiPnlSub", {
    fills,
    wins,
    fillsOrZero: fills || 0,
    start: fmtYenPlain(p.start_equity_jpy || 0),
  });

  $("feed-pills").innerHTML = (h.feeds || []).map(f => {
    const short = (EXCHANGES.find(e => e.id === f.exchange) || {}).short || f.exchange;
    const off = f.connected ? "" : " off";
    return `<div class="feedpill"><span class="dot${off}"></span><b>${short}</b><span class="ms mono">${f.latency_ms} ms</span></div>`;
  }).join("");
  $("ws-stat").textContent = t("wsConnected", { n: h.connected_feeds || 0, total: h.total_feeds || 4 });
  $("tick-stat").textContent = `${Math.round(h.ticks_per_sec || 0)}/s`;
  $("task-stat").textContent = h.tokio_tasks || 0;
  $("worker-stat").textContent = h.workers || 0;
  $("reconn-stat").textContent = h.reconnects || 0;
  $("mem-stat").textContent = `${h.mem_mb || 0} MB`;

  document.querySelectorAll("#fee-tabs .tab").forEach(btn => {
    btn.classList.toggle("on", btn.dataset.mode === state.fee_mode);
  });
  feeMode = state.fee_mode || feeMode;
}

function isAutoPause(reason) {
  return !!(reason && String(reason).startsWith("Daily max loss"));
}

function renderPause(state) {
  const settings = state.settings || {};
  const paused = !!settings.paper_paused;
  const reason = state.pause_reason || "";
  const auto = paused && isAutoPause(reason);
  const pauseBtn = $("pause-btn");
  const drawerBtn = $("drawer-pause-btn");
  const badge = $("pause-badge");
  const banner = $("pause-banner");
  pauseBtn.textContent = paused ? t("resumePaper") : t("pausePaper");
  drawerBtn.textContent = paused ? t("resumePaper") : t("pausePaper");
  pauseBtn.classList.toggle("paused", paused && !auto);
  pauseBtn.classList.toggle("auto", auto);
  drawerBtn.classList.toggle("paused", paused && !auto);
  drawerBtn.classList.toggle("auto", auto);
  badge.classList.toggle("hidden", !paused);
  badge.classList.toggle("auto", auto);
  badge.textContent = auto ? t("autoPaused") : t("paused");
  banner.classList.toggle("hidden", !paused);
  banner.classList.toggle("auto", auto);
  $("pause-banner-title").textContent = auto ? t("paperAutoPaused") : t("paperPaused");
  $("pause-banner-reason").textContent = reason ? locBackend(reason) : (paused ? t("operatorKill") : "");
  $("drawer-pause-reason").textContent = paused ? (reason ? locBackend(reason) : t("pausedShort")) : t("paperActive");
}

function fillSettingsForm(settings) {
  if (!settings) return;
  $("set-trade-size").value = settings.trade_size_jpy;
  $("set-min-trade").value = settings.min_trade_jpy ?? 1500;
  $("set-min-net").value = settings.min_net_bps;
  $("set-bnb").checked = !!settings.binance_bnb_discount;
  $("set-max-loss").value = settings.daily_max_loss_jpy == null ? "" : settings.daily_max_loss_jpy;
  $("set-cooldown").value = settings.cooldown_ms;
  $("set-stale").value = settings.stale_secs;
  $("set-start-jpy").value = settings.start_jpy_per_exchange;
  $("set-start-coin").value = settings.start_coin_jpy_per_exchange;
  $("set-max-trade").value = settings.max_trade_jpy;
  $("set-max-errors").value = settings.max_consecutive_errors;
  $("set-dynamic-sizing").checked = settings.dynamic_sizing !== false;
  $("set-rebalance-skew").value = settings.rebalance_skew_bps ?? 5;
  $("set-hard-leg").checked = settings.hard_leg_first !== false;
  $("set-book-age").value = settings.book_age_buffer_bps_per_100ms ?? 0.5;
  draftFeeMode = settings.fee_mode || "TakerTaker";
  document.querySelectorAll("#settings-fee-tabs .tab").forEach(btn => {
    btn.classList.toggle("on", btn.dataset.mode === draftFeeMode);
  });
}

function clearFieldErrors() {
  document.querySelectorAll("#settings-form .err").forEach(el => { el.textContent = ""; });
}

function showFieldErrors(errors) {
  clearFieldErrors();
  (errors || []).forEach(err => {
    const el = document.querySelector(`#settings-form .err[data-err="${err.field}"]`);
    if (el) el.textContent = locBackend(err.message);
  });
}

function readSettingsForm() {
  const maxLossRaw = $("set-max-loss").value.trim();
  return {
    trade_size_jpy: Number($("set-trade-size").value),
    min_trade_jpy: Number($("set-min-trade").value),
    min_net_bps: Number($("set-min-net").value),
    fee_mode: draftFeeMode,
    binance_bnb_discount: $("set-bnb").checked,
    cooldown_ms: Number($("set-cooldown").value),
    stale_secs: Number($("set-stale").value),
    paper_paused: !!(lastState && lastState.settings && lastState.settings.paper_paused),
    daily_max_loss_jpy: maxLossRaw === "" ? null : Number(maxLossRaw),
    start_jpy_per_exchange: Number($("set-start-jpy").value),
    start_coin_jpy_per_exchange: Number($("set-start-coin").value),
    max_trade_jpy: Number($("set-max-trade").value),
    max_consecutive_errors: Number($("set-max-errors").value),
    dynamic_sizing: $("set-dynamic-sizing").checked,
    rebalance_skew_bps: Number($("set-rebalance-skew").value),
    hard_leg_first: $("set-hard-leg").checked,
    book_age_buffer_bps_per_100ms: Number($("set-book-age").value),
  };
}

function validateClient(settings) {
  const errors = [];
  const checkRange = (field, value, integer) => {
    const [min, max] = LIMITS[field];
    if (!Number.isFinite(value) || value < min || value > max || (integer && !Number.isInteger(value))) {
      errors.push({ field, message: t("errBetween", { min, max }) });
    }
  };
  checkRange("trade_size_jpy", settings.trade_size_jpy, false);
  checkRange("min_trade_jpy", settings.min_trade_jpy, false);
  if (Number.isFinite(settings.min_trade_jpy) && Number.isFinite(settings.trade_size_jpy)
      && settings.min_trade_jpy > settings.trade_size_jpy) {
    errors.push({ field: "min_trade_jpy", message: t("errMinTradeVsSize", { size: settings.trade_size_jpy }) });
  }
  checkRange("min_net_bps", settings.min_net_bps, false);
  checkRange("cooldown_ms", settings.cooldown_ms, true);
  checkRange("stale_secs", settings.stale_secs, true);
  checkRange("start_jpy_per_exchange", settings.start_jpy_per_exchange, false);
  checkRange("start_coin_jpy_per_exchange", settings.start_coin_jpy_per_exchange, false);
  checkRange("max_trade_jpy", settings.max_trade_jpy, false);
  checkRange("max_consecutive_errors", settings.max_consecutive_errors, true);
  checkRange("rebalance_skew_bps", settings.rebalance_skew_bps, false);
  checkRange("book_age_buffer_bps_per_100ms", settings.book_age_buffer_bps_per_100ms, false);
  if (settings.daily_max_loss_jpy !== null) {
    checkRange("daily_max_loss_jpy", settings.daily_max_loss_jpy, false);
  }
  return errors;
}

function showToast(text) {
  const toast = $("toast");
  toast.textContent = text || t("savedActive");
  toast.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.add("hidden"), 2200);
}

function setDrawer(open) {
  settingsOpen = open;
  $("settings-drawer").classList.toggle("open", open);
  $("settings-drawer").setAttribute("aria-hidden", open ? "false" : "true");
  $("drawer-backdrop").classList.toggle("hidden", !open);
  if (open && lastState && lastState.settings && !settingsDirty) fillSettingsForm(lastState.settings);
}

async function saveSettings() {
  const status = $("settings-status");
  const payload = readSettingsForm();
  const clientErrors = validateClient(payload);
  if (clientErrors.length) {
    showFieldErrors(clientErrors);
    status.textContent = t("fixFields");
    status.classList.add("bad");
    return;
  }
  status.classList.remove("bad");
  status.textContent = t("saving");
  const res = await fetch("/api/settings", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) {
    showFieldErrors(body.errors || []);
    status.textContent = locBackend((body.errors && body.errors[0] && body.errors[0].message) || body.error || "") || t("saveFailed");
    status.classList.add("bad");
    return;
  }
  settingsDirty = false;
  clearFieldErrors();
  fillSettingsForm(body.settings);
  status.textContent = t("savedActive");
  showToast(t("savedActive"));
}

async function resetSettings() {
  const res = await fetch("/api/settings/reset", { method: "POST" });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) {
    $("settings-status").textContent = locBackend(body.error) || t("resetFailed");
    $("settings-status").classList.add("bad");
    return;
  }
  settingsDirty = false;
  fillSettingsForm(body.settings);
  $("settings-status").classList.remove("bad");
  $("settings-status").textContent = t("defaultsRestored");
  showToast(t("savedActive"));
}

async function togglePause() {
  const paused = !(lastState && lastState.settings && lastState.settings.paper_paused);
  await fetch("/api/paper/pause", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ paused }),
  });
}

function renderVenues(state) {
  const live = state.live || {};
  const rows = live.venues || [];
  $("venue-rows").innerHTML = rows.map(v => {
    const name = exchangeName(v.exchange);
    const cfg = v.configured ? `<span class="ok">${t("keysConfigured")}</span>` : `<span class="off">${t("keysMissing")}</span>`;
    const bal = v.balances || {};
    const coins = bal.coins || {};
    const coinTxt = Object.keys(coins).slice(0, 3).map(k => `${Number(coins[k]).toFixed(4)} ${k}`).join(" · ");
    const jpy = v.configured && bal.jpy_free != null ? fmtYenPlain(bal.jpy_free) : "—";
    const sync = v.last_sync ? fmtTime(v.last_sync) : t("neverSynced");
    const err = v.last_error
      ? `<small class="neg">${locBackend(v.last_error)}</small>`
      : `<small>${v.last_sync ? t("syncedAt", { time: sync }) : t("neverSynced")}</small>`;
    return `<div class="vrow"><div>${name}${err}</div><div>${cfg}</div><div class="mono">${jpy} JPY<br><small>${coinTxt || "—"}</small></div><div class="mono">${sync}</div></div>`;
  }).join("") || `<div class="vrow"><div>${t("noVenueStatus")}</div></div>`;
}

function renderLiveBlotter(state) {
  const rows = (state.live && state.live.recent_orders) || [];
  $("live-body").innerHTML = rows.map(r => {
    const route = `${exchangeName(r.buy_exchange)} → ${exchangeName(r.sell_exchange)}`;
    const ids = `${r.buy_order_id || "—"} / ${r.sell_order_id || "—"}`;
    const fills = `${Number(r.buy_filled_qty || 0).toFixed(6)} @ ${fmtPx(r.buy_avg_price, r.pair)} · ${Number(r.sell_filled_qty || 0).toFixed(6)} @ ${fmtPx(r.sell_avg_price, r.pair)}`;
    const badge = r.outcome === "FILLED" ? "pos" : r.outcome === "UNHEDGED_LEG" ? "unhedged" : "skip";
    return `<tr>
      <td class="mono">${fmtTime(r.ts)}</td>
      <td>${r.pair}</td>
      <td>${route}</td>
      <td class="mono">${ids}</td>
      <td class="r mono">${fills}</td>
      <td class="r"><span class="badge ${badge}">${window.M3_I18N.localizeOutcome(uiLang, r.outcome)}</span></td>
    </tr>`;
  }).join("") || `<tr><td colspan="6" style="color:#64748B">${t("noLiveExec")}</td></tr>`;
}

function renderLiveChrome(state) {
  const live = state.live || {};
  const armed = !!live.live_armed;
  const pill = $("mode-pill");
  pill.classList.toggle("live", armed);
  pill.classList.toggle("paper", !armed);
  $("arm-btn").classList.toggle("hidden", armed);
  $("disarm-btn").classList.toggle("hidden", !armed);
  $("kill-btn").classList.toggle("hidden", !armed);
  $("blotter-badge").textContent = armed ? t("badgeLive") : t("badgePaper");
  $("blotter-badge").className = armed ? "badge live" : "badge paper";

  const halt = live.unhedged_alert || live.live_halt_reason || live.kill_reason;
  const banner = $("halt-banner");
  if (halt && !haltDismissed) {
    banner.classList.remove("hidden");
    $("halt-title").textContent = live.unhedged_alert ? t("unhedgedTitle") : (live.kill_reason ? t("killSwitch") : t("liveHalted"));
    $("halt-text").textContent = locBackend(halt);
  } else if (!halt) {
    haltDismissed = false;
    banner.classList.add("hidden");
  }
}

function render(state) {
  lastState = state;
  renderHealth(state);
  renderPause(state);
  renderLiveChrome(state);
  renderMatrix(state);
  renderVenues(state);
  renderPortfolio(state);
  renderLog(state);
  renderLiveBlotter(state);
  if (settingsOpen && !settingsDirty && state.settings) fillSettingsForm(state.settings);
}

function connectWs() {
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(`${proto}://${location.host}/ws`);
  ws.onopen = () => {
    dashWsState = "live";
    $("dash-ws").textContent = t("dashLive");
  };
  ws.onclose = () => {
    dashWsState = "reconnecting";
    $("dash-ws").textContent = t("dashReconnect");
    setTimeout(connectWs, 1000);
  };
  ws.onerror = () => ws.close();
  ws.onmessage = (ev) => {
    try { render(JSON.parse(ev.data)); } catch (e) { console.warn(e); }
  };
}

async function pollFallback() {
  if (lastState) return;
  try {
    const res = await fetch("/api/state");
    if (res.ok) render(await res.json());
  } catch (_) {}
}

document.addEventListener("click", async (ev) => {
  const langBtn = ev.target.closest("#lang-toggle .lang-btn");
  if (langBtn) {
    setUiLang(langBtn.dataset.lang, true);
    return;
  }
  const pairBtn = ev.target.closest("#pair-tabs .tab");
  if (pairBtn) {
    selectedPair = pairBtn.dataset.pair;
    renderTabs();
    if (lastState) renderMatrix(lastState);
  }
  const feeBtn = ev.target.closest("#fee-tabs .tab");
  if (feeBtn) {
    feeMode = feeBtn.dataset.mode;
    await fetch("/api/fee-mode", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ fee_mode: feeMode }),
    });
  }
  const settingsFeeBtn = ev.target.closest("#settings-fee-tabs .tab");
  if (settingsFeeBtn) {
    draftFeeMode = settingsFeeBtn.dataset.mode;
    settingsDirty = true;
    document.querySelectorAll("#settings-fee-tabs .tab").forEach(btn => {
      btn.classList.toggle("on", btn.dataset.mode === draftFeeMode);
    });
  }
  if (ev.target.closest("#reset-btn")) {
    await fetch("/api/paper/reset", { method: "POST" });
  }
  if (ev.target.closest("#pause-btn") || ev.target.closest("#drawer-pause-btn")) {
    await togglePause();
  }
  if (ev.target.closest("#settings-btn")) setDrawer(true);
  if (ev.target.closest("#settings-close") || ev.target.id === "drawer-backdrop") setDrawer(false);
  if (ev.target.closest("#settings-reset")) await resetSettings();
  const blotterBtn = ev.target.closest("#blotter-tabs .tab");
  if (blotterBtn) {
    blotter = blotterBtn.dataset.blotter;
    document.querySelectorAll("#blotter-tabs .tab").forEach(btn => btn.classList.toggle("on", btn.dataset.blotter === blotter));
    $("paper-blotter").classList.toggle("hidden", blotter !== "paper");
    $("live-blotter").classList.toggle("hidden", blotter !== "live");
  }
  if (ev.target.id === "arm-btn") {
    const live = (lastState && lastState.live) || {};
    const settings = (lastState && lastState.settings) || {};
    const venues = (live.venues || []).filter(v => v.configured).map(v => exchangeName(v.exchange));
    $("arm-facts").innerHTML = [
      `<li>${t("armVenues", { venues: venues.join(", ") || t("armNone") })}</li>`,
      `<li>${t("armTradeSize", { value: "¥" + Math.round(settings.trade_size_jpy || lastState.trade_size_jpy || 0).toLocaleString(numLocale()) })}</li>`,
      `<li>${t("armMaxTrade", { value: "¥" + Math.round(settings.max_trade_jpy || 0).toLocaleString(numLocale()) })}</li>`,
      `<li>${t("armDailyLoss", { value: settings.daily_max_loss_jpy == null ? t("unlimitedWord") : "¥" + Math.round(settings.daily_max_loss_jpy).toLocaleString(numLocale()) })}</li>`,
      `<li>${t("armLiveFlag", { value: live.live_flag ? t("armLiveEnabled") : t("armLiveMissing") })}</li>`,
    ].join("");
    $("arm-confirm").value = "";
    $("arm-error").classList.add("hidden");
    $("arm-modal").classList.remove("hidden");
  }
  if (ev.target.id === "arm-cancel") $("arm-modal").classList.add("hidden");
  if (ev.target.id === "arm-submit") {
    const confirm = $("arm-confirm").value.trim();
    const res = await fetch("/api/live/arm", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ confirm }),
    });
    const body = await res.json().catch(() => ({}));
    if (!res.ok) {
      $("arm-error").textContent = locBackend(body.error) || t("armRejected");
      $("arm-error").classList.remove("hidden");
    } else {
      $("arm-modal").classList.add("hidden");
      haltDismissed = false;
    }
  }
  if (ev.target.id === "disarm-btn") await fetch("/api/live/disarm", { method: "POST" });
  if (ev.target.id === "kill-btn") {
    haltDismissed = false;
    await fetch("/api/live/kill", { method: "POST" });
  }
  if (ev.target.id === "sync-bal-btn") await fetch("/api/live/sync-balances", { method: "POST" });
  if (ev.target.id === "halt-dismiss") {
    haltDismissed = true;
    $("halt-banner").classList.add("hidden");
  }
});

$("settings-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  await saveSettings();
});
$("settings-form").addEventListener("input", () => { settingsDirty = true; });
$("settings-form").addEventListener("change", () => { settingsDirty = true; });

uiLang = resolveUiLang();
applyStaticI18n();
renderTabs();
connectWs();
setInterval(pollFallback, 1500);
fetch("/api/settings").then(r => r.ok ? r.json() : null).then(body => {
  if (body && body.settings) fillSettingsForm(body.settings);
}).catch(() => {});
