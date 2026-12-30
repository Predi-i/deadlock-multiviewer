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
    const BRIDGE_URL = "https://predi-i.github.io/deadlock-multiviewer/mv_bridge.html";

    let hostPanel = null;
    let bridgeReady = false;
    let reloadDelaySec = RELOAD_MIN_SEC;
    let lastTitle = "";
    let lastSeq = 0;
    let outSeq = 0;
    let lastSentKey = "";
    let lastSentMs = 0;
    let hudBinding = null;
    let bindingCheckMs = 0;
    let loggedObserveState = "";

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
        if (title === "MV_INIT") {
            bridgeReady = false;
            lastTitle = "";
            lastSeq = 0;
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
            // Panorama re-emits HTMLTitle with the unchanged document.title on every
            // SetURL(BRIDGE_URL + "#" + ...) hash push; ignore duplicate bridge_ready frames.
            if (bridgeReady && title === lastTitle) {
                return;
            }
            bridgeReady = true;
            reloadDelaySec = RELOAD_MIN_SEC;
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

    function readCardHeroId(card) {
        const badge = card.FindChildTraverse("HeroBadge");
        if (badge && badge.IsValid()) {
            const parsedId = Number(badge.heroid);
            if (Number.isInteger(parsedId) && parsedId > 0) {
                return parsedId;
            }
        }
        return 0;
    }

    function readCardIdentity(card) {
        const id = readCardHeroId(card);
        let name = "";
        let hero = "";
        const names = card.FindChild("PlayerNameNWContainer") || card.FindChildTraverse?.("PlayerNameNWContainer") || card;
        const pLabels = names?.FindChildrenWithClassTraverse?.("PlayerName");
        if (pLabels && pLabels.length > 0 && pLabels[0].text) {
            name = stripHtml(pLabels[0].text);
        }
        const hLabels = names?.FindChildrenWithClassTraverse?.("HeroName");
        if (hLabels && hLabels.length > 0 && hLabels[0].text) {
            hero = stripHtml(hLabels[0].text);
        }
        return { id, name, hero };
    }

    function readCardScreenX(card) {
        try {
            if (typeof card.GetPositionWithinWindow === "function") {
                const pos = card.GetPositionWithinWindow();
                if (pos && Number.isFinite(pos.x)) {
                    return pos.x;
                }
            }
        } catch (_) {}
        if (Number.isFinite(card.actualxoffset)) {
            return card.actualxoffset;
        }
        const rawPos = card.style?.position;
        if (typeof rawPos === "string" && rawPos.length > 0) {
            const px = parseFloat(rawPos);
            if (Number.isFinite(px)) {
                return px;
            }
        }
        return null;
    }

    function readTeamTopBarEntries(teamPanel, reverseDomFallback) {
        const items = [];
        if (!teamPanel || !teamPanel.IsValid()) {
            return items;
        }
        const contents = teamPanel.FindChild("PlayerContents");
        const container = contents && contents.IsValid() ? contents.FindChild("PlayersContainer") : null;
        if (!container || !container.IsValid() || !container.GetChildCount) {
            return items;
        }
        const pCount = container.GetChildCount();
        for (let p = 0; p < pCount; p++) {
            const card = container.GetChild(p);
            if (!card || !card.IsValid() || card.visible === false || card.style?.visibility === "collapse") {
                continue;
            }
            // Note: live CitadelHudTopBarPlayer panels can still carry the "Empty" CSS class;
            // determine populated cards by actual hero/name content instead of checking "Empty".
            const { id, name, hero } = readCardIdentity(card);
            if (id <= 0 && !name && !hero) {
                continue;
            }
            items.push({ id, name, hero, x: readCardScreenX(card), domIndex: p });
        }
        if (items.length > 1) {
            const allHaveX = items.every(item => item.x !== null);
            const minX = allHaveX ? Math.min(...items.map(item => item.x)) : 0;
            const maxX = allHaveX ? Math.max(...items.map(item => item.x)) : 0;
            if (allHaveX && maxX - minX > 1) {
                items.sort((a, b) => (a.x - b.x) || (a.domIndex - b.domIndex));
            } else if (reverseDomFallback) {
                items.reverse();
            }
        }
        return items.map(({ id, name, hero }) => ({ id, name, hero }));
    }

    function readTopBarOrder(topBar, root) {
        if (!topBar || !topBar.IsValid()) {
            return { team2: [], team3: [] };
        }
        const teams = topBar.FindChild("TeamsContainer") || topBar.FindChildTraverse?.("TeamsContainer");
        if (!teams || !teams.IsValid() || !teams.GetChildCount) {
            return { team2: [], team3: [] };
        }
        let friendly = teams.FindChild("TeamFriendly");
        let enemy = teams.FindChild("TeamEnemy");
        if (!friendly || !enemy) {
            const count = teams.GetChildCount();
            for (let t = 0; t < count; t++) {
                const child = teams.GetChild(t);
                if (!child || !child.IsValid()) {
                    continue;
                }
                if (!friendly && (child.id === "TeamFriendly" || child.BHasClass("team1") || child.BHasClass("friend"))) {
                    friendly = child;
                } else if (!enemy && (child.id === "TeamEnemy" || child.BHasClass("team2") || child.BHasClass("enemy"))) {
                    enemy = child;
                }
            }
        }
        // Street Brawl CSS uses `flow-children: left` on team1's PlayersContainer when screen X is unavailable.
        const isStreetBrawl = Boolean(root?.BHasClass("gamemode_streetbrawl") || topBar.BHasClass("gStreetBrawl"));
        return {
            team2: readTeamTopBarEntries(friendly, isStreetBrawl),
            team3: readTeamTopBarEntries(enemy, false),
        };
    }

    function findSpectatorCard(topBar) {
        if (topBar && topBar.IsValid()) {
            const teams = topBar.FindChild("TeamsContainer") || topBar.FindChildTraverse?.("TeamsContainer");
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
                        if (card && card.IsValid() && card.visible !== false && card.BHasClass("SpectatorTarget")) {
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
                const ident = readCardIdentity(card);
                if (ident.id > 0) {
                    heroId = ident.id;
                }
                playerName = ident.name;
                heroName = ident.hero;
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
        if (hudBinding?.root === root) {
            const topOk = Boolean(hudBinding.topBar?.IsValid());
            const clockOk = Boolean(hudBinding.clockLabel?.IsValid());
            const specOk = Boolean(hudBinding.specBar?.IsValid());
            if (topOk && clockOk && specOk) {
                return hudBinding;
            }
            if (now - bindingCheckMs < 1000
                && (!hudBinding.topBar || topOk)
                && (!hudBinding.clockLabel || clockOk)
                && (!hudBinding.specBar || specOk)) {
                return hudBinding;
            }
        }
        const core = findChildByClass(root, "HudCore");
        // Other HUD mods (e.g. QOLLOCK's QOLRateSrc_top wrapper) may reparent TopBar under HudCore.
        const topBar = core?.FindChild("TopBar")
            || core?.FindChildTraverse?.("TopBar")
            || null;
        const gameClock = topBar && findChildByClass(topBar, "GameClock");
        const clockLabel = gameClock?.FindChild("GameTime")
            || topBar?.FindChildTraverse?.("GameTime")
            || null;
        const specBar = core?.FindChild("gameplay_hud")?.FindChild("spectate_container")?.FindChild("spectate_bar")
            || core?.FindChildTraverse?.("spectate_bar")
            || null;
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
            loggedObserveState = "";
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
        const { team2, team3 } = readTopBarOrder(topBar, root);
        const observeSig = `${topBar ? 1 : 0}|${clockText ? 1 : 0}`;
        if (observeSig !== loggedObserveState) {
            loggedObserveState = observeSig;
            $.Msg(
                `${TAG} Observing HUD: topBar=${topBar ? "ok" : "missing"} clock=${clockText || "missing"} hero_id=${heroId || "-"}`
            );
        }
        return {
            type: "sync",
            clock_text: clockText || null,
            spectating: playerName || null,
            spectating_hero: heroName || null,
            spectating_hero_id: heroId,
            is_spectator: true,
            is_freecam: isFreecam,
            topbar_team2: team2.length > 0 ? team2 : null,
            topbar_team3: team3.length > 0 ? team3 : null,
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

        const encodeEntries = list => (list || []).map(e => `${e.id}:${e.name}:${e.hero}`).join(",");
        const t2Key = encodeEntries(state.topbar_team2);
        const t3Key = encodeEntries(state.topbar_team3);
        const stateKey = `${state.clock_text || ""}|${state.spectating_hero_id || 0}|${state.spectating || ""}|${state.spectating_hero || ""}|${state.is_spectator ? 1 : 0}|${state.is_freecam ? 1 : 0}|${t2Key}|${t3Key}`;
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
