/* Command Deck UI strings. API enums and JSON field names stay English. */
(function (global) {
  const STRINGS = {
    en: {
      docTitle: "M³ — Money Making Machine",
      brandAria: "M³ — Money Making Machine",
      brandSub: "Money Making Machine",
      langGroup: "Language",
      armLive: "Arm Live",
      disarm: "Disarm",
      killSwitch: "KILL SWITCH",
      pausePaper: "Pause Paper",
      resumePaper: "Resume Paper",
      settings: "Settings",
      paused: "PAUSED",
      autoPaused: "AUTO-PAUSED",
      snapshot: "Snapshot",
      uptime: "uptime",
      paperPaused: "Paper trading paused",
      paperAutoPaused: "Paper trading auto-paused",
      operatorKill: "Operator kill switch is on.",
      liveHalted: "LIVE HALTED",
      unhedgedTitle: "UNHEDGED LEG",
      dismiss: "Dismiss",
      kpiBest: "Best Net Spread Now",
      waitingBooks: "waiting for books…",
      kpiPnl: "Paper P&L Today",
      simulatedFills: "simulated fills",
      kpiFeeds: "Active Feeds",
      kpiLatency: "Engine Latency",
      latencyHint: "median feed → decision",
      matrixTitle: "Live Cross-Exchange Spread Matrix",
      matrixTag: "net of fees · row = buy, column = sell · VWAP depth",
      legendProfit: "Profitable (net > 0)",
      legendNear: "Near hurdle (net −0.05% to 0)",
      legendBelow: "Below fees",
      booksTitle: "top of book · best bid / best ask",
      booksTitlePair: "{pair} top of book · best bid / best ask",
      matrixCorner: "BUY ↓ &nbsp;/&nbsp; SELL →",
      askShort: "ask {px}",
      grossShort: "gross {pct}",
      buyHere: "buy here",
      sellHere: "sell here",
      bid: "Bid",
      ask: "Ask",
      venueTitle: "Live Venue Status & Balances",
      venueTag: "env keys only · secrets never leave the process",
      syncBalances: "Sync balances",
      keysConfigured: "configured",
      keysMissing: "no keys",
      syncedAt: "synced {time}",
      neverSynced: "never",
      noVenueStatus: "No venue status yet",
      portfolioTitle: "Paper-Trading Portfolio",
      portfolioTag: "simulated balances · pre-funded on each exchange",
      resetPaper: "Reset paper",
      totalEquity: "Total equity",
      rebalance: "rebalance",
      alts: "ETH / alts",
      logTitle: "Simulated Trades & Opportunity Log",
      blotterPaper: "Paper / Log",
      blotterLive: "Live Orders",
      feeTaker: "Taker-Taker",
      feeMaker: "Maker-Taker",
      badgePaper: "PAPER",
      badgeLive: "LIVE",
      colTime: "Time",
      colPair: "Pair",
      colRoute: "Route",
      colSize: "Size",
      colNet: "Net",
      colResult: "Result",
      colIds: "Buy / Sell IDs",
      colFills: "Fills",
      colOutcome: "Outcome",
      waitingScan: "Waiting for the first scan…",
      noLiveExec: "No live executions yet.",
      resultPaperFill: "PAPER FILL",
      resultWatch: "WATCH",
      resultBelow: "BELOW FEES",
      outcomeFilled: "FILLED",
      outcomeUnhedged: "UNHEDGED_LEG",
      outcomeRejected: "REJECTED",
      outcomeError: "ERROR",
      outcomeSkipped: "SKIPPED_NO_FILL",
      liveResult: "LIVE {outcome}",
      engineHealth: "Rust Engine<br>Health",
      wsLabel: "WebSocket",
      wsConnected: "{n}/{total} connected",
      ticksLabel: "Ticks",
      tokioTasks: "Tokio tasks",
      workers: "Workers",
      reconnects: "Reconnects",
      mem: "Mem",
      dashConnecting: "dashboard ws: connecting",
      dashLive: "dashboard ws: live",
      dashReconnect: "dashboard ws: reconnecting",
      liveControls: "Live Controls",
      liveControlsHint: "Changes apply immediately and persist in SQLite across restarts.",
      close: "Close",
      sectionExec: "Execution",
      tradeSize: "Trade Size ¥",
      tradeSizeHint: "M³ accepts clips down to ¥100. Live Japanese exchanges still enforce their own per-pair minimum order sizes.",
      minTradeSize: "Min Trade Size (JPY)",
      minTradeSizeHint: "Dynamic sizing skips clips below this notional so live venues do not reject undersized lots.",
      dynamicSizing: "Dynamic Optimal Sizing",
      rebalanceSkew: "Rebalance Skew (bps)",
      rebalanceSkewHint: "Relax the hurdle when a route improves inventory balance. 0 disables skew.",
      hardLegFirst: "Hard-Leg-First Execution",
      bookAgeBuffer: "Book-Age Buffer (bps/100ms)",
      bookAgeBufferHint: "Adds extra hurdle as books age so stale quotes need more margin.",
      dynClip: "dyn ¥{size}",
      sizeQtyTitle: "{qty} {asset}",
      sizeDynTitle: "{qty} {asset} · dynamically sized",
      minNet: "Min Net Spread bps",
      feeMode: "Fee Mode",
      bnbDiscount: "Binance BNB 25% Discount",
      sectionSafety: "Timing & Safety",
      paperTrading: "Paper Trading",
      dailyMaxLoss: "Daily Max Loss Cap ¥",
      unlimited: "Unlimited",
      dailyMaxLossHint: "Leave empty for unlimited. Applies to paper and live realized P&L.",
      maxTrade: "Max Trade ¥",
      maxTradeHint: "Hard per-trade live cap. Live size is clamped to this value. Clips down to ¥100 are accepted; venues still enforce pair minimums in live mode.",
      maxErrors: "Max Consecutive Errors",
      maxErrorsHint: "Live circuit breaker. Auto-disarms after this many exchange errors.",
      cooldown: "Cooldown ms",
      staleTimeout: "Stale Book Timeout sec",
      sectionCapital: "Paper Capital",
      startJpy: "Starting JPY / Exchange",
      startCoin: "Starting Coin Value / Exchange",
      capitalNote: "These starting balances apply the next time you click <b>Reset paper</b>.",
      applySave: "Apply & Save",
      resetDefaults: "Reset to Defaults",
      savedActive: "Saved & active",
      saving: "Saving…",
      fixFields: "Fix the highlighted fields before saving.",
      saveFailed: "Save failed.",
      resetFailed: "Reset failed.",
      defaultsRestored: "Defaults restored and active",
      paperActive: "Paper trading is active.",
      pausedShort: "Paused",
      armTitle: "Arm live trading",
      armWarn: "This sends <b>real orders</b> with real funds. The process is currently disarmed. Confirm the limits below, then type <code>ARM_LIVE</code>.",
      armTypeConfirm: "Type ARM_LIVE to confirm",
      cancel: "Cancel",
      confirmArm: "Confirm arm",
      armRejected: "arm rejected",
      armVenues: "Active venues: <b>{venues}</b>",
      armNone: "none",
      armTradeSize: "trade_size_jpy: <b>{value}</b>",
      armMaxTrade: "max_trade_jpy: <b>{value}</b>",
      armDailyLoss: "daily_max_loss_jpy: <b>{value}</b>",
      armLiveFlag: "--live flag: <b>{value}</b>",
      armLiveEnabled: "enabled",
      armLiveMissing: "NOT SET — arming will be rejected",
      unlimitedWord: "unlimited",
      kpiBestSub: "{pair} · Buy <b>{buy}</b> → Sell <b>{sell}</b> · gross {gross}",
      kpiPnlSub: "{fills} simulated fills · win rate {wins}/{fillsOrZero} · start {start}",
      kpiLatSub: "median feed → decision · p99 {p99} ms · {tps} ticks/s",
      matrixTagLive: "net of {fees} fees · row = buy, column = sell · VWAP ¥{size}",
      feeTakerWord: "taker",
      feeMakerWord: "maker-taker",
      feeHintTaker: "taker {rate}",
      modePaperLive: "PAPER MODE · LIVE FEEDS",
      modePaperDemo: "PAPER MODE · DEMO FEEDS",
      modeLiveLive: "LIVE ARMED · LIVE FEEDS",
      modeLiveDemo: "LIVE ARMED · DEMO FEEDS",
      errBetween: "must be between {min} and {max}",
      errMinTradeVsSize: "must be less than or equal to trade_size_jpy ({size})",
      errDailyLoss: "must be empty (unlimited) or between 10 and 100000000",
      vwapHint: "VWAP",
    },
    ja: {
      docTitle: "M³ — Money Making Machine",
      brandAria: "M³ — Money Making Machine",
      brandSub: "暗号資産アービトラージ",
      langGroup: "表示言語",
      armLive: "本番稼働を有効化",
      disarm: "本番稼働を解除",
      killSwitch: "緊急停止 (KILL SWITCH)",
      pausePaper: "ペーパー一時停止",
      resumePaper: "ペーパー再開",
      settings: "設定",
      paused: "一時停止中",
      autoPaused: "自動停止中",
      snapshot: "スナップショット",
      uptime: "稼働時間",
      paperPaused: "ペーパー取引を一時停止中",
      paperAutoPaused: "ペーパー取引を自動停止",
      operatorKill: "オペレーターによる緊急停止が有効です。",
      liveHalted: "本番取引停止",
      unhedgedTitle: "片足約定アラート（アンヘッジ検知）",
      dismiss: "閉じる",
      kpiBest: "現在の最良純スプレッド",
      waitingBooks: "板情報を待機中…",
      kpiPnl: "本日のペーパー損益",
      simulatedFills: "仮想約定",
      kpiFeeds: "接続中フィード",
      kpiLatency: "エンジン遅延",
      latencyHint: "フィード→判定の中央値",
      matrixTitle: "取引所間スプレッド一覧",
      matrixTag: "手数料控除後 · 買い → 売り · VWAP",
      legendProfit: "利益あり（純スプレッド > 0）",
      legendNear: "閾値付近（純 −0.05%〜0）",
      legendBelow: "手数料割れ",
      booksTitle: "最良気配 · 買気配 / 売気配",
      booksTitlePair: "{pair} 最良気配 · 買気配 / 売気配",
      matrixCorner: "買い ↓ &nbsp;/&nbsp; 売り →",
      askShort: "売気配 {px}",
      grossShort: "粗 {pct}",
      buyHere: "買い",
      sellHere: "売り",
      bid: "買気配",
      ask: "売気配",
      venueTitle: "取引所API接続・実残高",
      venueTag: "環境変数のキーのみ · 秘密情報はプロセス外に出ません",
      syncBalances: "残高同期",
      keysConfigured: "APIキー設定済",
      keysMissing: "未設定",
      syncedAt: "{time} に同期",
      neverSynced: "未同期",
      noVenueStatus: "取引所ステータスはまだありません",
      portfolioTitle: "ペーパーポートフォリオ",
      portfolioTag: "仮想残高 · 各取引所に初期資金を配置済み",
      resetPaper: "ペーパー残高リセット",
      totalEquity: "総評価額",
      rebalance: "要リバランス",
      alts: "ETH / アルト",
      logTitle: "仮想約定・機会ログ",
      blotterPaper: "ペーパー / ログ",
      blotterLive: "本番注文履歴",
      feeTaker: "テイカー・テイカー",
      feeMaker: "メイカー・テイカー",
      badgePaper: "ペーパー",
      badgeLive: "本番",
      colTime: "時刻",
      colPair: "銘柄",
      colRoute: "経路",
      colSize: "取引額",
      colNet: "純スプレッド",
      colResult: "結果",
      colIds: "買/売 注文ID",
      colFills: "約定",
      colOutcome: "結果",
      waitingScan: "初回スキャンを待機中…",
      noLiveExec: "本番約定はまだありません。",
      resultPaperFill: "ペーパー約定",
      resultWatch: "監視中",
      resultBelow: "手数料割れ",
      outcomeFilled: "約定済",
      outcomeUnhedged: "片足約定",
      outcomeRejected: "拒否",
      outcomeError: "エラー",
      outcomeSkipped: "未約定スキップ",
      liveResult: "本番 {outcome}",
      engineHealth: "エンジン<br>稼働状況",
      wsLabel: "WebSocket",
      wsConnected: "{n}/{total} 接続",
      ticksLabel: "ティック",
      tokioTasks: "Tokioタスク",
      workers: "ワーカー",
      reconnects: "再接続",
      mem: "メモリ",
      dashConnecting: "画面更新: 接続中",
      dashLive: "画面更新: 受信中",
      dashReconnect: "画面更新: 再接続中",
      liveControls: "ライブ設定",
      liveControlsHint: "変更は即時反映され、再起動後も SQLite に保持されます。",
      close: "閉じる",
      sectionExec: "執行設定",
      tradeSize: "1回あたりの取引額 (円)",
      tradeSizeHint: "M³ は ¥100 からのクリップに対応します。本番では各国内取引所が銘柄ごとの最低注文数量を別途適用します。",
      minTradeSize: "最小取引額 (JPY)",
      minTradeSizeHint: "動的サイズ計算はこの金額未満のクリップを見送り、本番取引所の最低注文数量で拒否されないようにします。",
      dynamicSizing: "動的最適サイズ計算",
      rebalanceSkew: "リバランス優遇幅 (bps)",
      rebalanceSkewHint: "在庫バランスを改善する経路のハードルを緩めます。0 で無効です。",
      hardLegFirst: "薄板先行執行 (Hard-Leg-First)",
      bookAgeBuffer: "板遅延バッファ (bps/100ms)",
      bookAgeBufferHint: "板が古くなるほど追加のハードルを課し、鮮度の低い気配にはより厚いマージンを要求します。",
      dynClip: "動的 ¥{size}",
      sizeQtyTitle: "{qty} {asset}",
      sizeDynTitle: "{qty} {asset} · 動的サイズ",
      minNet: "最低純スプレッド (bps)",
      feeMode: "手数料モード",
      bnbDiscount: "Binance BNB 25%手数料割引",
      sectionSafety: "タイミング・リスク管理",
      paperTrading: "ペーパー取引",
      dailyMaxLoss: "日次最大損失上限 (円)",
      unlimited: "無制限",
      dailyMaxLossHint: "空欄で無制限。ペーパーおよび本番の実現損益に適用されます。",
      maxTrade: "最大取引額上限 (円)",
      maxTradeHint: "本番の1回あたり上限。本番サイズはこの値に制限されます。¥100 からのクリップも受け付けますが、本番では取引所ごとの最低注文数量が適用されます。",
      maxErrors: "連続エラー停止回数",
      maxErrorsHint: "本番サーキットブレーカー。取引所エラーがこの回数連続すると自動解除します。",
      cooldown: "クールダウン (ms)",
      staleTimeout: "板データ鮮度上限 (秒)",
      sectionCapital: "ペーパー初期資金",
      startJpy: "初期日本円残高 / 取引所",
      startCoin: "初期暗号資産評価額 / 取引所",
      capitalNote: "これらの初期残高は、次回 <b>ペーパー残高リセット</b> を押したときに適用されます。",
      applySave: "適用して保存",
      resetDefaults: "初期値に戻す",
      savedActive: "保存して反映済み",
      saving: "保存中…",
      fixFields: "強調表示された項目を修正してから保存してください。",
      saveFailed: "保存に失敗しました。",
      resetFailed: "初期化に失敗しました。",
      defaultsRestored: "初期値を復元して反映済み",
      paperActive: "ペーパー取引は稼働中です。",
      pausedShort: "一時停止中",
      armTitle: "本番稼働を有効化",
      armWarn: "実際の資金で<b>本番注文</b>を送信します。現在は解除状態です。以下の上限を確認し、<code>ARM_LIVE</code> と入力してください。",
      armTypeConfirm: "確認のため ARM_LIVE と入力",
      cancel: "キャンセル",
      confirmArm: "本番稼働を確定",
      armRejected: "本番稼働の有効化が拒否されました",
      armVenues: "稼働対象の取引所: <b>{venues}</b>",
      armNone: "なし",
      armTradeSize: "1回あたりの取引額: <b>{value}</b>",
      armMaxTrade: "最大取引額上限: <b>{value}</b>",
      armDailyLoss: "日次最大損失上限: <b>{value}</b>",
      armLiveFlag: "--live フラグ: <b>{value}</b>",
      armLiveEnabled: "有効",
      armLiveMissing: "未設定 — 有効化は拒否されます",
      unlimitedWord: "無制限",
      kpiBestSub: "{pair} · 買い <b>{buy}</b> → 売り <b>{sell}</b> · 粗 {gross}",
      kpiPnlSub: "仮想約定 {fills} 件 · 勝率 {wins}/{fillsOrZero} · 開始時 {start}",
      kpiLatSub: "中央値 · p99 {p99} ms · {tps}/s",
      matrixTagLive: "{fees}手数料控除後 · 買い → 売り · VWAP ¥{size}",
      feeTakerWord: "テイカー",
      feeMakerWord: "メイカー・テイカー",
      feeHintTaker: "テイカー {rate}",
      modePaperLive: "ペーパーモード · ライブ板",
      modePaperDemo: "ペーパーモード · デモ板",
      modeLiveLive: "本番稼働中 (LIVE)",
      modeLiveDemo: "本番稼働中 (LIVE) · デモ板",
      errBetween: "{min} 以上 {max} 以下で入力してください",
      errMinTradeVsSize: "trade_size_jpy（{size}）以下で入力してください",
      errDailyLoss: "空欄（無制限）または 10 以上 100000000 以下で入力してください",
      vwapHint: "出来高加重平均価格",
    },
  };

  const BACKEND_JA = {
    "Paused by operator": "オペレーターにより一時停止",
    "manual disarm": "手動で本番稼働を解除しました",
    "kill switch": "緊急停止が作動しました",
    "unknown fee_mode": "不明な手数料モードです",
    "must be a number": "数値を入力してください",
    "must be TakerTaker or MakerTaker": "テイカー・テイカーまたはメイカー・テイカーを指定してください",
    "must be a boolean": "真偽値を指定してください",
    "must be a non-negative integer": "0以上の整数を入力してください",
    "must be a positive integer": "正の整数を入力してください",
    "must be null or a positive number": "空欄または正の数値を入力してください",
    "must be empty (unlimited) or a positive JPY amount": "空欄（無制限）または正の円金額を入力してください",
    "must be empty (unlimited) or between 10 and 100000000": "空欄（無制限）または 10 以上 100000000 以下で入力してください",
    "expected a JSON object": "JSONオブジェクトを送信してください",
    "live arming rejected: start the process with --live": "本番稼働を拒否しました: プロセスを --live 付きで起動してください",
    "live arming rejected: confirm token must be ARM_LIVE": "本番稼働を拒否しました: 確認文字列は ARM_LIVE である必要があります",
    "live arming rejected: at least 2 exchanges must have API keys configured": "本番稼働を拒否しました: 少なくとも2取引所でAPIキーを設定してください",
  };

  function interpolate(template, vars) {
    if (!vars) return template;
    return String(template).replace(/\{(\w+)\}/g, (_, key) =>
      vars[key] === undefined || vars[key] === null ? "" : String(vars[key])
    );
  }

  function t(lang, key, vars) {
    const table = STRINGS[lang] || STRINGS.en;
    const raw = table[key] != null ? table[key] : STRINGS.en[key];
    return interpolate(raw != null ? raw : key, vars);
  }

  function localizeBackend(lang, text) {
    if (text == null || text === "") return "";
    if (lang !== "ja") return String(text);
    const src = String(text);
    if (BACKEND_JA[src]) return BACKEND_JA[src];

    let m = src.match(/^must be between (.+) and (.+)$/);
    if (m) return `${m[1]} 以上 ${m[2]} 以下で入力してください`;

    m = src.match(/^must be less than or equal to trade_size_jpy \((.+)\)$/);
    if (m) return `trade_size_jpy（${m[1]}）以下で入力してください`;

    m = src.match(/^invalid JSON: (.+)$/);
    if (m) return `JSONが不正です: ${m[1]}`;

    m = src.match(
      /^Daily max loss reached: today's realized paper P&L ¥(-?[\d.]+) is at or below [−-]¥([\d.]+)$/
    );
    if (m) {
      return `日次最大損失に到達: 本日のペーパー実現損益 ¥${m[1]} が −¥${m[2]} 以下です`;
    }

    m = src.match(
      /^daily max loss breached: live realized P&L ¥(-?[\d.]+)(?: ≤ [−-]¥([\d.]+))?$/
    );
    if (m) {
      return m[2]
        ? `日次最大損失を超過: 本番実現損益 ¥${m[1]} ≤ −¥${m[2]}`
        : `日次最大損失を超過: 本番実現損益 ¥${m[1]}`;
    }

    m = src.match(
      /^UNHEDGED LEG on (\S+) (.+) → (.+): buy filled ([\d.]+) \/ sell filled ([\d.]+)\. Live trading auto-disarmed\.$/
    );
    if (m) {
      return `片足約定アラート（アンヘッジ検知）: ${m[1]} ${m[2]} → ${m[3]} で買い約定 ${m[4]} / 売り約定 ${m[5]}。本番取引を自動解除しました。`;
    }

    m = src.match(/^circuit breaker: (\d+) consecutive exchange errors \(limit (\d+)\)$/);
    if (m) {
      return `サーキットブレーカー: 取引所エラーが ${m[1]} 回連続（上限 ${m[2]}）`;
    }

    return src;
  }

  function localizeMode(lang, mode) {
    const map = {
      "PAPER MODE · LIVE FEEDS": "modePaperLive",
      "PAPER MODE · DEMO FEEDS": "modePaperDemo",
      "LIVE ARMED · LIVE FEEDS": "modeLiveLive",
      "LIVE ARMED · DEMO FEEDS": "modeLiveDemo",
    };
    const key = map[mode];
    return key ? t(lang, key) : mode || t(lang, "modePaperLive");
  }

  function localizeLogResult(lang, result) {
    if (result === "PAPER FILL") return t(lang, "resultPaperFill");
    if (result === "WATCH") return t(lang, "resultWatch");
    if (result === "BELOW FEES") return t(lang, "resultBelow");
    const live = String(result || "").match(/^LIVE (.+)$/);
    if (live) return t(lang, "liveResult", { outcome: localizeOutcome(lang, live[1]) });
    return result;
  }

  function localizeOutcome(lang, outcome) {
    if (outcome === "FILLED") return t(lang, "outcomeFilled");
    if (outcome === "UNHEDGED_LEG") return t(lang, "outcomeUnhedged");
    if (outcome === "REJECTED") return t(lang, "outcomeRejected");
    if (outcome === "ERROR") return t(lang, "outcomeError");
    if (outcome === "SKIPPED_NO_FILL") return t(lang, "outcomeSkipped");
    return outcome;
  }

  function localizeFeeHint(lang, hint) {
    if (!hint) return "";
    if (hint === "maker-taker") return t(lang, "feeMakerWord");
    const m = String(hint).match(/^taker (.+)$/);
    if (m) return t(lang, "feeHintTaker", { rate: m[1] });
    return hint;
  }

  global.M3_I18N = {
    STRINGS,
    t,
    localizeBackend,
    localizeMode,
    localizeLogResult,
    localizeOutcome,
    localizeFeeHint,
  };
})(window);
