// Deadlock Multiviewer Bridge (Panorama HUD script)
// Connects to the local Deadlock Multiviewer WebSocket server via CitadelHTMLPanel:
//   Multiviewer -> Panorama : document.title ("MV:{...}") -> HTMLTitle event
//   Panorama -> Multiviewer : SetURL(BRIDGE_URL + "#" + encodeURIComponent(json)) -> hashchange
(() => {
    "use strict";

    const context = $.GetContextPanel();
    if (context.mvBridgeMounted) {
        return;
    }
    context.mvBridgeMounted = true;

    const TAG = "[MV_BRIDGE]";
    const TITLE_PREFIX = "MV:";
    const POLL_INTERVAL_SEC = 0.25;
    const HEARTBEAT_INTERVAL_MS = 2000;
    const RELOAD_MIN_SEC = 5.0;
    const RELOAD_MAX_SEC = 60.0;

    // Deadlock's SetURL filter only permits valid https:// URLs.
    // Relay source lives in Deadlock-Mod/relay/bridge.html; it opens ws://127.0.0.1:47821/ws locally inside CEF.
    const BRIDGE_URL = "https://modding-predi.github.io/qollock-relay/mv_bridge.html";

    let hostPanel = null;
    let bridgeReady = false;
    let reloadDelaySec = RELOAD_MIN_SEC;
    let lastTitle = "";
    let lastSeq = 0;
    let lastReadyMs = 0;
    let outSeq = 0;
    let lastSentKey = "";
    let lastSentMs = 0;
    let hudBinding = null;
    let bindingCheckMs = 0;

    $.Msg(`${TAG} Panorama script loaded`);

    function getHudRoot() {
        for (let panel = context; panel?.IsValid(); panel = panel.GetParent()) {
            if (panel.id === "Hud") {
                return panel;
            }
        }
        return null;
    }

    function findChildByClass(parent, name) {
        const count = parent.GetChildCount();
        for (let index = 0; index < count; index++) {
            const child = parent.GetChild(index);
            if (child.IsValid() && child.BHasClass(name)) {
                return child;
            }
        }
        return null;
    }

    function stripHtml(text) {
        return String(text || "").replace(/<[^>]*>/g, "").trim();
    }

    function isObserving(root) {
        return root?.BHasClass("watching_broadcast") || root?.BHasClass("TeamSpectator");
    }

    function handleSpectate(msg) {
        // Use spec_target with CCitadelPlayerPawn entity index (m_hHeroPawn).
        // Never use spec_player: it resolves m_hPawn, which becomes C_CitadelObserverPawn
        // when the player is dead (with null m_pModifierProp) and crashes CitadelHudMinimap.
        const pawnIndex = Number(msg.pawn_index);
        if (bridgeReady && Number.isSafeInteger(pawnIndex) && pawnIndex > 0 &&
            pawnIndex <= 0x7fffffff && isObserving(getHudRoot())) {
            $.DispatchEvent("CitadelConCommand", `spec_target ${pawnIndex}`);
            $.Msg(`${TAG} Switch -> spec_target ${pawnIndex} (hero_id=${msg.hero_id || "-"} ${msg.hero || msg.name || ""})`);
        }
    }

    function onTitle(panel, title) {
        if (panel !== hostPanel || !context.IsValid()) {
            return;
        }
        if (typeof title !== "string" || !title.startsWith(TITLE_PREFIX)) {
            return;
        }

        let msg;
        try {
            msg = JSON.parse(title.slice(TITLE_PREFIX.length));
        } catch (_) {
            return;
        }
        if (!msg || typeof msg !== "object") {
            return;
        }

        const seq = typeof msg.seq === "number" ? msg.seq : null;

        if (msg.cmd === "bridge_ready") {
            const now = Date.now();
            if (bridgeReady && title === lastTitle && now - lastReadyMs < 250) {
                return;
            }
            bridgeReady = true;
            reloadDelaySec = RELOAD_MIN_SEC;
            lastReadyMs = now;
            lastTitle = title;
            lastSeq = seq ?? 0;
            lastSentKey = "";
            $.Msg(`${TAG} Connected to Multiviewer on port ${msg.port || 47821}`);
            pushSync(true);
            return;
        }

        if (title === lastTitle) {
            return;
        }
        if (seq !== null && seq <= lastSeq) {
            return;
        }
        lastTitle = title;
        if (seq !== null) {
            lastSeq = seq;
        }

        if (msg.cmd === "bridge_closed") {
            bridgeReady = false;
            reloadDelaySec = RELOAD_MIN_SEC;
        } else if (msg.cmd === "spectate") {
            handleSpectate(msg);
        }
    }

    function findSpectatorCard(topBar) {
        if (topBar && topBar.IsValid()) {
            const teams = topBar.FindChild("TeamsContainer");
            if (teams && teams.IsValid() && teams.GetChildCount) {
                const teamCount = teams.GetChildCount();
                for (let t = 0; t < teamCount; t++) {
                    const teamPanel = teams.GetChild(t);
                    if (!teamPanel || !teamPanel.IsValid()) {
                        continue;
                    }
                    const contents = teamPanel.FindChild("PlayerContents");
                    const container = contents && contents.IsValid() ? contents.FindChild("PlayersContainer") : null;
                    if (!container || !container.IsValid() || !container.GetChildCount) {
                        continue;
                    }
                    const pCount = container.GetChildCount();
                    for (let p = 0; p < pCount; p++) {
                        const card = container.GetChild(p);
                        if (card && card.IsValid() && !card.BHasClass("Empty") && card.BHasClass("SpectatorTarget")) {
                            return card;
                        }
                    }
                }
            }
        }
        return null;
    }

    function readSpectatorTarget(topBar, specBar) {
        let playerName = "";
        let heroName = "";
        let heroId = null;

        const isRoaming = Boolean(specBar && specBar.IsValid() && specBar.BHasClass("spectateModeRoaming"));
        const isSpectatingUnit = Boolean(specBar && specBar.IsValid() && specBar.BHasClass("spectatingUnit"));

        if (!isRoaming) {
            const card = findSpectatorCard(topBar);
            if (card) {
                const badge = card.FindChildTraverse("HeroBadge");
                if (badge && badge.IsValid()) {
                    const parsedId = Number(badge.heroid);
                    if (Number.isInteger(parsedId) && parsedId > 0) {
                        heroId = parsedId;
                    }
                }
                const names = card.FindChild("PlayerNameNWContainer");
                const pLabels = names?.FindChildrenWithClassTraverse("PlayerName");
                if (pLabels && pLabels.length > 0 && pLabels[0].text) {
                    playerName = stripHtml(pLabels[0].text);
                }
                const hLabels = names?.FindChildrenWithClassTraverse("HeroName");
                if (hLabels && hLabels.length > 0 && hLabels[0].text) {
                    heroName = stripHtml(hLabels[0].text);
                }
            }

            if (!playerName && isSpectatingUnit && specBar && specBar.IsValid()) {
                const target = specBar.FindChildTraverse("spectate_target");
                if (target && target.IsValid()) {
                    const labels = target.FindChildrenWithClassTraverse("playerName");
                    if (labels && labels.length > 0 && labels[0].text) {
                        playerName = stripHtml(labels[0].text);
                    }
                }
            }
        }

        return {
            playerName,
            heroName,
            heroId,
            hasTarget: Boolean(!isRoaming && (playerName || heroId)),
            isFreecam: isRoaming,
        };
    }

    function bindHud() {
        const root = getHudRoot();
        if (!root || !root.IsValid()) {
            return null;
        }
        const now = Date.now();
        if (hudBinding?.root === root
            && hudBinding.topBar?.IsValid()
            && (!hudBinding.clockLabel || hudBinding.clockLabel.IsValid())
            && (!hudBinding.specBar || hudBinding.specBar.IsValid())
            && now - bindingCheckMs < 1000) {
            return hudBinding;
        }
        const core = findChildByClass(root, "HudCore");
        const topBar = core?.FindChild("TopBar");
        const gameClock = topBar && findChildByClass(topBar, "GameClock");
        const clockLabel = gameClock?.FindChild("GameTime");
        const specBar = core?.FindChild("gameplay_hud")?.FindChild("spectate_container")?.FindChild("spectate_bar");
        hudBinding = { root, topBar, clockLabel, specBar };
        bindingCheckMs = now;
        return hudBinding;
    }

    function readHudState() {
        const binding = bindHud();
        if (!binding) {
            return null;
        }
        const { root, topBar, clockLabel, specBar } = binding;
        if (!isObserving(root)) {
            return {
                type: "sync",
                clock_text: null,
                spectating: null,
                spectating_hero: null,
                spectating_hero_id: null,
                is_spectator: false,
                is_freecam: false,
            };
        }
        const clockText = clockLabel && clockLabel.IsValid() && clockLabel.text
            ? stripHtml(clockLabel.text)
            : "";

        const { playerName, heroName, heroId, isFreecam } = readSpectatorTarget(topBar, specBar);
        return {
            type: "sync",
            clock_text: clockText || null,
            spectating: playerName || null,
            spectating_hero: heroName || null,
            spectating_hero_id: heroId,
            is_spectator: true,
            is_freecam: isFreecam,
        };
    }

    function pushSync(force) {
        if (!bridgeReady || !hostPanel || !hostPanel.IsValid()) {
            return;
        }
        const state = readHudState();
        if (!state) {
            return;
        }

        const stateKey = `${state.clock_text || ""}|${state.spectating_hero_id || 0}|${state.spectating || ""}|${state.spectating_hero || ""}|${state.is_spectator ? 1 : 0}|${state.is_freecam ? 1 : 0}`;
        const now = Date.now();
        if (!force && stateKey === lastSentKey && now - lastSentMs < HEARTBEAT_INTERVAL_MS) {
            return;
        }

        try {
            const payload = { ...state, seq: ++outSeq };
            const encoded = encodeURIComponent(JSON.stringify(payload));
            hostPanel.SetURL(`${BRIDGE_URL}#${encoded}`);
            lastSentKey = stateKey;
            lastSentMs = now;
        } catch (_) {
            // Ignore transient SetURL errors while HUD reloads.
        }
    }

    function scheduleSync() {
        $.Schedule(POLL_INTERVAL_SEC, () => {
            if (!hostPanel || !hostPanel.IsValid()) {
                return;
            }
            if (!context.IsValid()) {
                hostPanel.DeleteAsync(0.0);
                return;
            }
            pushSync(false);
            scheduleSync();
        });
    }

    function scheduleReloadWatchdog() {
        const delay = reloadDelaySec;
        $.Schedule(delay, () => {
            if (!hostPanel || !hostPanel.IsValid() || !context.IsValid()) {
                return;
            }
            if (!bridgeReady) {
                lastTitle = "";
                lastSeq = 0;
                reloadDelaySec = Math.min(reloadDelaySec * 2.0, RELOAD_MAX_SEC);
                try {
                    hostPanel.SetURL(BRIDGE_URL);
                } catch (_) {}
            }
            scheduleReloadWatchdog();
        });
    }

    function mountBridge() {
        if (!context.IsValid()) {
            return;
        }
        const parent = getHudRoot();
        if (!parent || !parent.IsValid()) {
            $.Schedule(1.0, mountBridge);
            return;
        }
        const existing = parent.FindChild("MVBridgeHost");
        if (existing && existing.IsValid()) {
            existing.DeleteAsync(0.0);
        }
        hostPanel = $.CreatePanel("CitadelHTMLPanel", parent, "MVBridgeHost");
        if (!hostPanel || !hostPanel.IsValid()) {
            $.Warning(`${TAG} Failed to create CitadelHTMLPanel`);
            $.Schedule(1.0, mountBridge);
            return;
        }
        // Keep a tiny on-screen non-hittest visible surface so Chromium timers & hashchange stay active.
        hostPanel.hittest = false;
        hostPanel.hittestchildren = false;
        hostPanel.acceptsfocus = false;
        hostPanel.style.width = "2px";
        hostPanel.style.height = "2px";
        hostPanel.style.opacity = "0.01";
        hostPanel.style.visibility = "visible";
        hostPanel.style.position = "0px 0px 0px";

        $.RegisterEventHandler("HTMLTitle", hostPanel, onTitle);
        $.Msg(`${TAG} Loading the WebSocket relay`);
        hostPanel.SetURL(BRIDGE_URL);

        scheduleSync();
        scheduleReloadWatchdog();
    }

    $.Schedule(1.0, mountBridge);
})();
