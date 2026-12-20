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
  const pnl = p.realized_pnl_jpy || 0;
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

function render(state) {
  lastState = state;
  renderHealth(state);
  renderMatrix(state);
  renderPortfolio(state);
  renderLog(state);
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
  if (ev.target.id === "reset-btn") {
    await fetch("/api/paper/reset", { method: "POST" });
  }
});

renderTabs();
connectWs();
setInterval(pollFallback, 1500);
