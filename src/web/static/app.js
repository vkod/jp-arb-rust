const EXCHANGES = [
  { id: "binance_japan", name: "Binance Japan", short: "Binance JP" },
  { id: "gmo_coin", name: "GMO Coin", short: "GMO Coin" },
  { id: "bitbank", name: "bitbank", short: "bitbank" },
  { id: "coincheck", name: "Coincheck", short: "Coincheck" },
];
const PAIRS = ["BTC/JPY", "ETH/JPY", "SOL/JPY", "XRP/JPY", "DOGE/JPY"];
const FEE_HINT = {
  binance_japan: "taker 0.10%",
  gmo_coin: "taker 0.05%",
  bitbank: "taker 0.10–0.12%",
  coincheck: "taker 0%",
};

let selectedPair = "ETH/JPY";
let feeMode = "TakerTaker";
let lastState = null;
let settingsOpen = false;
let settingsDirty = false;
let draftFeeMode = "TakerTaker";
let toastTimer = null;
let blotter = "paper";
let haltDismissed = false;

const LIMITS = {
  trade_size_jpy: [1000, 10000000],
  min_net_bps: [-100, 1000],
  cooldown_ms: [0, 600000],
  stale_secs: [1, 300],
  start_jpy_per_exchange: [0, 100000000],
  start_coin_jpy_per_exchange: [0, 100000000],
  max_trade_jpy: [1000, 5000000],
  max_consecutive_errors: [1, 20],
};

function $(id) { return document.getElementById(id); }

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
    "¥" + abs.toLocaleString("en-US", { maximumFractionDigits: digits, minimumFractionDigits: digits });
}
function fmtYenPlain(n) {
  if (n === null || n === undefined || Number.isNaN(n)) return "—";
  return "¥" + Math.round(n).toLocaleString("en-US");
}
function fmtPx(n, pair) {
  if (n === null || n === undefined) return "—";
  const digits = pair === "XRP/JPY" || pair === "DOGE/JPY" ? 3 : 0;
  return "¥" + Number(n).toLocaleString("en-US", { maximumFractionDigits: digits, minimumFractionDigits: digits });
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
  return d.toLocaleTimeString("en-GB", { hour12: false, timeZone: "Asia/Tokyo" });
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
  let html = `<tr><th class="rh">BUY ↓ &nbsp;/&nbsp; SELL →</th>`;
  for (const ex of EXCHANGES) html += `<th>${ex.name}</th>`;
  html += `</tr>`;
  for (const buy of EXCHANGES) {
    const q = bookFor(state, pair, buy.id);
    const ask = q && q.top.ask != null ? fmtPx(q.top.ask, pair) : "—";
    html += `<tr><td class="rh">${buy.name}<small>ask ${ask}</small></td>`;
    for (const sell of EXCHANGES) {
      if (buy.id === sell.id) {
        html += `<td><div class="cell self">—</div></td>`;
        continue;
      }
      const opp = oppFor(state, pair, buy.id, sell.id);
      if (!opp) {
        html += `<td><div class="cell self">…</div></td>`;
        continue;
      }
      const cls = netClass(opp.net_pct);
      html += `<td><div class="cell ${cls}"><div class="n mono">${fmtPct(opp.net_pct)}</div><div class="g mono">gross ${fmtPct(opp.gross_pct)}</div></div></td>`;
    }
    html += `</tr>`;
  }
  $("matrix").innerHTML = html;
  $("books-title").textContent = `${pair} top of book · best bid / best ask`;
  $("matrix-tag").textContent = `net of ${feeMode === "MakerTaker" ? "maker-taker" : "taker"} fees · row = buy, column = sell · VWAP ¥${Math.round(state.trade_size_jpy).toLocaleString("en-US")}`;

  const best = (state.opportunities || []).filter(o => o.pair === pair && o.depth_ok)
    .sort((a, b) => b.net_pct - a.net_pct)[0];
  $("books").innerHTML = EXCHANGES.map(ex => {
    const q = bookFor(state, pair, ex.id);
    let label = ex.name;
    let hot = "";
    if (best && best.buy_exchange === ex.id) { label += " · buy here"; hot = " hot"; }
    if (best && best.sell_exchange === ex.id) { label += " · sell here"; hot = " hot"; }
    const bid = q ? fmtPx(q.top.bid, pair) : "—";
    const ask = q ? fmtPx(q.top.ask, pair) : "—";
    return `<div class="bk${hot}"><div class="ex">${label}</div>
      <div class="row"><span>Bid</span><b class="mono">${bid}</b></div>
      <div class="row"><span>Ask</span><b class="mono">${ask}</b></div></div>`;
  }).join("");
}

function renderPortfolio(state) {
  const p = state.portfolio || {};
  $("eq-total").textContent = fmtYenPlain(p.equity_jpy);
  const start = p.start_equity_jpy || 1;
  const marked = (p.equity_jpy || 0) - start;
  const pct = (marked / start) * 100;
  const delta = $("eq-delta");
  delta.textContent = `${marked >= 0 ? "+" : "−"}¥${Math.abs(Math.round(marked)).toLocaleString("en-US")} (${marked >= 0 ? "+" : "−"}${Math.abs(pct).toFixed(2)}%)`;
  delta.style.color = marked >= 0 ? "#34D399" : "#FB7185";

  $("portfolio-rows").innerHTML = (p.exchanges || []).map(ex => {
    const jpy = ex.jpy || 0;
    const coins = ex.coins || [];
    const btc = coins.find(c => c.asset === "BTC");
    const btcVal = btc ? btc.qty * btc.mark_jpy : 0;
    const altVal = coins.filter(c => c.asset !== "BTC").reduce((s, c) => s + c.qty * c.mark_jpy, 0);
    const total = Math.max(1, jpy + btcVal + altVal);
    const topCoin = coins.slice().sort((a, b) => (b.qty * b.mark_jpy) - (a.qty * a.mark_jpy))[0];
    const warn = ex.needs_rebalance ? ` <span class="warn">rebalance</span>` : "";
    const feeLabel = feeMode === "MakerTaker" ? "maker-taker" : (FEE_HINT[ex.exchange] || "");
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

function renderLog(state) {
  const rows = state.log || [];
  $("log-body").innerHTML = rows.map(r => {
    const cls = netClass(r.net_pct);
    let badge = "watch";
    let label = r.result;
    if (r.result === "PAPER FILL") {
      badge = "pos";
      const pnl = r.pnl_jpy || 0;
      label = `PAPER FILL ${pnl >= 0 ? "+" : "−"}¥${Math.abs(Math.round(pnl)).toLocaleString("en-US")}`;
    } else if (r.result === "BELOW FEES") {
      badge = "skip";
    }
    return `<tr>
      <td class="mono">${fmtTime(r.ts)}</td>
      <td>${r.pair}</td>
      <td>${r.route}</td>
      <td class="r mono ${cls}">${fmtPct(r.net_pct)}</td>
      <td class="r"><span class="badge ${badge}">${label}</span></td>
    </tr>`;
  }).join("") || `<tr><td colspan="5" style="color:#64748B">Waiting for the first scan…</td></tr>`;
}

function renderHealth(state) {
  const h = state.health || {};
  $("mode-label").textContent = h.mode || "PAPER MODE · LIVE FEEDS";
  $("clock").textContent = state.clock_jst || "—";
  $("uptime").textContent = fmtUptime(h.uptime_secs || 0);
  $("kpi-feeds").textContent = `${h.connected_feeds || 0} / ${h.total_feeds || 4}`;
  $("kpi-lat").textContent = `${h.decision_latency_ms || 0} ms`;
  $("kpi-lat-sub").textContent = `median feed → decision · p99 ${h.decision_latency_p99_ms || 0} ms · ${Math.round(h.ticks_per_sec || 0)} ticks/s`;

  const best = state.best;
  if (best) {
    $("kpi-best").textContent = fmtPct(best.net_pct);
    $("kpi-best-sub").innerHTML = `${best.pair} · Buy <b>${exchangeName(best.buy_exchange)}</b> → Sell <b>${exchangeName(best.sell_exchange)}</b> · gross ${fmtPct(best.gross_pct)}`;
  } else {
    $("kpi-best").textContent = "—";
    $("kpi-best-sub").textContent = "waiting for books…";
  }

  const p = state.portfolio || {};
  const daily = state.daily_realized_pnl_jpy;
  const pnl = (daily === null || daily === undefined) ? (p.realized_pnl_jpy || 0) : daily;
  $("kpi-pnl").textContent = `${pnl >= 0 ? "+" : "−"}¥${Math.abs(Math.round(pnl)).toLocaleString("en-US")}`;
  const fills = p.fill_count || 0;
  const wins = p.win_count || 0;
  $("kpi-pnl-sub").textContent = `${fills} simulated fills · win rate ${wins}/${fills || 0} · start ${fmtYenPlain(p.start_equity_jpy || 0)}`;

  $("feed-pills").innerHTML = (h.feeds || []).map(f => {
    const short = (EXCHANGES.find(e => e.id === f.exchange) || {}).short || f.exchange;
    const off = f.connected ? "" : " off";
    return `<div class="feedpill"><span class="dot${off}"></span><b>${short}</b><span class="ms mono">${f.latency_ms} ms</span></div>`;
  }).join("");
  $("ws-stat").textContent = `${h.connected_feeds || 0}/${h.total_feeds || 4} connected`;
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
  pauseBtn.textContent = paused ? "Resume Paper" : "Pause Paper";
  drawerBtn.textContent = paused ? "Resume Paper" : "Pause Paper";
  pauseBtn.classList.toggle("paused", paused && !auto);
  pauseBtn.classList.toggle("auto", auto);
  drawerBtn.classList.toggle("paused", paused && !auto);
  drawerBtn.classList.toggle("auto", auto);
  badge.classList.toggle("hidden", !paused);
  badge.classList.toggle("auto", auto);
  badge.textContent = auto ? "AUTO-PAUSED" : "PAUSED";
  banner.classList.toggle("hidden", !paused);
  banner.classList.toggle("auto", auto);
  $("pause-banner-title").textContent = auto ? "Paper trading auto-paused" : "Paper trading paused";
  $("pause-banner-reason").textContent = reason || (paused ? "Operator kill switch is on." : "");
  $("drawer-pause-reason").textContent = paused ? (reason || "Paused") : "Paper trading is active.";
}

function fillSettingsForm(settings) {
  if (!settings) return;
  $("set-trade-size").value = settings.trade_size_jpy;
  $("set-min-net").value = settings.min_net_bps;
  $("set-bnb").checked = !!settings.binance_bnb_discount;
  $("set-max-loss").value = settings.daily_max_loss_jpy == null ? "" : settings.daily_max_loss_jpy;
  $("set-cooldown").value = settings.cooldown_ms;
  $("set-stale").value = settings.stale_secs;
  $("set-start-jpy").value = settings.start_jpy_per_exchange;
  $("set-start-coin").value = settings.start_coin_jpy_per_exchange;
  $("set-max-trade").value = settings.max_trade_jpy;
  $("set-max-errors").value = settings.max_consecutive_errors;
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
    if (el) el.textContent = err.message;
  });
}

function readSettingsForm() {
  const maxLossRaw = $("set-max-loss").value.trim();
  return {
    trade_size_jpy: Number($("set-trade-size").value),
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
  };
}

function validateClient(settings) {
  const errors = [];
  const checkRange = (field, value, integer) => {
    const [min, max] = LIMITS[field];
    if (!Number.isFinite(value) || value < min || value > max || (integer && !Number.isInteger(value))) {
      errors.push({ field, message: `must be between ${min} and ${max}` });
    }
  };
  checkRange("trade_size_jpy", settings.trade_size_jpy, false);
  checkRange("min_net_bps", settings.min_net_bps, false);
  checkRange("cooldown_ms", settings.cooldown_ms, true);
  checkRange("stale_secs", settings.stale_secs, true);
  checkRange("start_jpy_per_exchange", settings.start_jpy_per_exchange, false);
  checkRange("start_coin_jpy_per_exchange", settings.start_coin_jpy_per_exchange, false);
  checkRange("max_trade_jpy", settings.max_trade_jpy, false);
  checkRange("max_consecutive_errors", settings.max_consecutive_errors, true);
  if (settings.daily_max_loss_jpy !== null && (!(settings.daily_max_loss_jpy > 0) || !Number.isFinite(settings.daily_max_loss_jpy))) {
    errors.push({ field: "daily_max_loss_jpy", message: "must be empty (unlimited) or a positive JPY amount" });
  }
  return errors;
}

function showToast(text) {
  const toast = $("toast");
  toast.textContent = text || "Saved & active";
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
    status.textContent = "Fix the highlighted fields before saving.";
    status.classList.add("bad");
    return;
  }
  status.classList.remove("bad");
  status.textContent = "Saving…";
  const res = await fetch("/api/settings", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) {
    showFieldErrors(body.errors || []);
    status.textContent = (body.errors && body.errors[0] && body.errors[0].message) || body.error || "Save failed.";
    status.classList.add("bad");
    return;
  }
  settingsDirty = false;
  clearFieldErrors();
  fillSettingsForm(body.settings);
  status.textContent = "Saved & active";
  showToast("Saved & active");
}

async function resetSettings() {
  const res = await fetch("/api/settings/reset", { method: "POST" });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) {
    $("settings-status").textContent = body.error || "Reset failed.";
    $("settings-status").classList.add("bad");
    return;
  }
  settingsDirty = false;
  fillSettingsForm(body.settings);
  $("settings-status").classList.remove("bad");
  $("settings-status").textContent = "Defaults restored and active";
  showToast("Saved & active");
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
    const cfg = v.configured ? `<span class="ok">configured</span>` : `<span class="off">no keys</span>`;
    const bal = v.balances || {};
    const coins = bal.coins || {};
    const coinTxt = Object.keys(coins).slice(0, 3).map(k => `${Number(coins[k]).toFixed(4)} ${k}`).join(" · ");
    const jpy = v.configured && bal.jpy_free != null ? fmtYenPlain(bal.jpy_free) : "—";
    const sync = v.last_sync ? fmtTime(v.last_sync) : "never";
    const err = v.last_error ? `<small class="neg">${v.last_error}</small>` : `<small>synced ${sync}</small>`;
    return `<div class="vrow"><div>${name}${err}</div><div>${cfg}</div><div class="mono">${jpy} JPY<br><small>${coinTxt || "—"}</small></div><div class="mono">${sync}</div></div>`;
  }).join("") || `<div class="vrow"><div>No venue status yet</div></div>`;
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
      <td class="r"><span class="badge ${badge}">${r.outcome}</span></td>
    </tr>`;
  }).join("") || `<tr><td colspan="6" style="color:#64748B">No live executions yet.</td></tr>`;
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
  $("blotter-badge").textContent = armed ? "LIVE" : "PAPER";
  $("blotter-badge").className = armed ? "badge live" : "badge paper";

  const halt = live.unhedged_alert || live.live_halt_reason || live.kill_reason;
  const banner = $("halt-banner");
  if (halt && !haltDismissed) {
    banner.classList.remove("hidden");
    $("halt-title").textContent = live.unhedged_alert ? "UNHEDGED LEG" : (live.kill_reason ? "KILL SWITCH" : "LIVE HALTED");
    $("halt-text").textContent = halt;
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
  ws.onopen = () => { $("dash-ws").textContent = "dashboard ws: live"; };
  ws.onclose = () => {
    $("dash-ws").textContent = "dashboard ws: reconnecting";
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
      `<li>Active venues: <b>${venues.join(", ") || "none"}</b></li>`,
      `<li>trade_size_jpy: <b>¥${Math.round(settings.trade_size_jpy || lastState.trade_size_jpy || 0).toLocaleString("en-US")}</b></li>`,
      `<li>max_trade_jpy: <b>¥${Math.round(settings.max_trade_jpy || 0).toLocaleString("en-US")}</b></li>`,
      `<li>daily_max_loss_jpy: <b>${settings.daily_max_loss_jpy == null ? "unlimited" : "¥" + Math.round(settings.daily_max_loss_jpy).toLocaleString("en-US")}</b></li>`,
      `<li>--live flag: <b>${live.live_flag ? "enabled" : "NOT SET — arming will be rejected"}</b></li>`,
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
      $("arm-error").textContent = body.error || "arm rejected";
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

document.title = "M³ — Money Making Machine";
renderTabs();
connectWs();
setInterval(pollFallback, 1500);
fetch("/api/settings").then(r => r.ok ? r.json() : null).then(body => {
  if (body && body.settings) fillSettingsForm(body.settings);
}).catch(() => {});
