import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

class Panel {
    constructor(id, classes = [], children = []) {
        this.id = id;
        this.classes = new Set(classes);
        this.children = children;
        this.style = {};
        for (const child of children) child.parent = this;
    }

    IsValid() { return true; }
    GetParent() { return this.parent; }
    FindChild(id) { return this.children.find(child => child.id === id) ?? null; }
    BHasClass(name) { return this.classes.has(name); }
    GetChildCount() { return this.children.length; }
    GetChild(index) { return this.children[index]; }
    descendants() {
        return this.children.flatMap(child => [child, ...child.descendants()]);
    }
    FindChildTraverse(id) {
        return this.descendants().find(child => child.id === id) ?? null;
    }
    FindChildrenWithClassTraverse(name) {
        return this.descendants().filter(child => child.BHasClass(name));
    }
}

test("Panorama reports the game clock and active POV, and switches by pawn only as spectator", async () => {
    const clock = Object.assign(new Panel("GameTime"), { text: "17:00" });
    const badge = Object.assign(new Panel("HeroBadge"), { heroid: 14 });
    const playerName = Object.assign(new Panel("", ["PlayerName"]), { text: "Player A" });
    const card = new Panel("", ["SpectatorTarget"], [
        badge,
        new Panel("PlayerNameNWContainer", [], [playerName]),
    ]);
    const topBar = new Panel("TopBar", [], [
        new Panel("", ["GameClock"], [clock]),
        new Panel("TeamsContainer", [], [
            new Panel("TeamFriendly", [], [
                new Panel("PlayerContents", [], [new Panel("PlayersContainer", [], [card])]),
            ]),
        ]),
    ]);
    const context = new Panel("CitadelHudCombatLog");
    const root = new Panel("Hud", ["watching_broadcast"], [
        new Panel("", ["HudCore"], [topBar]),
        context,
        Object.assign(new Panel("GameTime"), { text: "99:59" }),
    ]);
    const callbacks = [];
    const messages = [];
    const commands = [];
    let rejectNextUrl = false;
    let title;
    let host;
    const script = await readFile(
        new URL("../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js", import.meta.url),
        "utf8",
    );
    runInNewContext(script, {
        $: {
            GetContextPanel: () => context,
            Schedule: (delay, callback) => callbacks.push({ delay, callback }),
            CreatePanel: (type, parent, id) => {
                assert.equal(type, "CitadelHTMLPanel");
                assert.equal(parent, root);
                host = new Panel(id);
                host.SetURL = url => {
                    if (rejectNextUrl) {
                        rejectNextUrl = false;
                        throw new Error("CEF is reloading");
                    }
                    const hash = new URL(url).hash;
                    if (hash) messages.push(JSON.parse(decodeURIComponent(hash.slice(1))));
                };
                return host;
            },
            RegisterEventHandler: (event, panel, listener) => {
                assert.equal(event, "HTMLTitle");
                assert.equal(panel, host);
                title = (msg, sender = host) => listener(sender, `MV:${JSON.stringify(msg)}`);
            },
            DispatchEvent: (event, command) => commands.push([event, command]),
            Msg() {},
        },
    });

    const poll = () => callbacks.splice(callbacks.findIndex(item => item.delay === 0.25), 1)[0].callback();
    callbacks.shift().callback();
    title({ cmd: "bridge_ready", seq: 1 });
    assert.equal(messages.at(-1).clock_text, "17:00");
    assert.equal(messages.at(-1).spectating_hero_id, 14);
    clock.text = "";
    title({ cmd: "spectate", seq: 2, pawn_index: 245, slot: 11 });
    title({ cmd: "spectate", seq: 2, pawn_index: 246, slot: 11 });
    title({ cmd: "spectate", seq: 3, pawn_index: 0, slot: 11 });
    assert.deepEqual(commands, [["CitadelConCommand", "spec_target 245"]]);

    badge.heroid = 23;
    clock.text = "17:01";
    poll();
    assert.equal(messages.at(-1).clock_text, "17:01");
    assert.equal(messages.at(-1).spectating_hero_id, 23);

    clock.text = "17:02";
    rejectNextUrl = true;
    poll();
    assert.equal(messages.at(-1).clock_text, "17:01");
    poll();
    assert.equal(messages.at(-1).clock_text, "17:02");

    root.classes.clear();
    card.classes.clear();
    title({ cmd: "spectate", seq: 4, pawn_index: 245, slot: 11 });
    assert.equal(commands.length, 1);
    poll();
    assert.equal(messages.at(-1).is_spectator, false);
    assert.equal(messages.at(-1).spectating_hero_id, null);
});

test("Panorama clears spectated hero and reports is_freecam in spectateModeRoaming", async () => {
    const clock = Object.assign(new Panel("GameTime"), { text: "19:30" });
    const badge = Object.assign(new Panel("HeroBadge"), { heroid: 14 });
    const playerName = Object.assign(new Panel("", ["PlayerName"]), { text: "Player A" });
    const card = new Panel("", ["SpectatorTarget"], [
        badge,
        new Panel("PlayerNameNWContainer", [], [playerName]),
    ]);
    const topBar = new Panel("TopBar", [], [
        new Panel("", ["GameClock"], [clock]),
        new Panel("TeamsContainer", [], [
            new Panel("TeamFriendly", [], [
                new Panel("PlayerContents", [], [new Panel("PlayersContainer", [], [card])]),
            ]),
        ]),
    ]);
    const staleLabel = Object.assign(new Panel("", ["playerName"]), { text: "Stale Name" });
    const specBar = new Panel("spectate_bar", ["spectatingUnit"], [
        new Panel("spectate_target", [], [staleLabel]),
    ]);
    const gameplayHud = new Panel("gameplay_hud", [], [
        new Panel("spectate_container", [], [specBar]),
    ]);
    const context = new Panel("CitadelHudCombatLog");
    const root = new Panel("Hud", ["watching_broadcast"], [
        new Panel("", ["HudCore"], [topBar, gameplayHud]),
        context,
    ]);
    const callbacks = [];
    const messages = [];
    let title;
    let host;
    const script = await readFile(
        new URL("../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js", import.meta.url),
        "utf8",
    );
    runInNewContext(script, {
        $: {
            GetContextPanel: () => context,
            Schedule: (delay, callback) => callbacks.push({ delay, callback }),
            CreatePanel: (_type, _parent, id) => {
                host = new Panel(id);
                host.SetURL = url => {
                    const hash = new URL(url).hash;
                    if (hash) messages.push(JSON.parse(decodeURIComponent(hash.slice(1))));
                };
                return host;
            },
            RegisterEventHandler: (_event, _panel, listener) => {
                title = (msg, sender = host) => listener(sender, `MV:${JSON.stringify(msg)}`);
            },
            DispatchEvent() {},
            Msg() {},
        },
    });

    const poll = () => callbacks.splice(callbacks.findIndex(item => item.delay === 0.25), 1)[0].callback();
    callbacks.shift().callback();
    title({ cmd: "bridge_ready", seq: 1 });
    assert.equal(messages.at(-1).is_freecam, false);
    assert.equal(messages.at(-1).spectating_hero_id, 14);

    // Observer switches to Freecam: spectateModeRoaming appears, stale card/label may linger.
    specBar.classes.delete("spectatingUnit");
    specBar.classes.add("spectateModeRoaming");
    poll();
    assert.equal(messages.at(-1).is_spectator, true);
    assert.equal(messages.at(-1).is_freecam, true);
    assert.equal(messages.at(-1).spectating_hero_id, null);
    assert.equal(messages.at(-1).spectating, null);
});

test("Panorama finds TopBar and GameTime when wrapped by HUD mods (e.g. QOLRateSrc_top)", async () => {
    const clock = Object.assign(new Panel("GameTime"), { text: "12:34" });
    const badge = Object.assign(new Panel("HeroBadge"), { heroid: 19 });
    const playerName = Object.assign(new Panel("", ["PlayerName"]), { text: "tovrust" });
    const card = new Panel("", ["SpectatorTarget"], [
        badge,
        new Panel("PlayerNameNWContainer", [], [playerName]),
    ]);
    const topBar = new Panel("TopBar", [], [
        new Panel("", ["GameClock"], [clock]),
        new Panel("TeamsContainer", [], [
            new Panel("TeamFriendly", [], [
                new Panel("PlayerContents", [], [new Panel("PlayersContainer", [], [card])]),
            ]),
        ]),
    ]);
    const wrappedTopBar = new Panel("QOLRateSrc_top", ["QOLRateSrc"], [topBar]);
    const context = new Panel("CitadelHudCombatLog");
    const root = new Panel("Hud", ["watching_broadcast"], [
        new Panel("", ["HudCore"], [wrappedTopBar]),
        context,
        Object.assign(new Panel("GameTime"), { text: "99:59" }),
    ]);
    const callbacks = [];
    const messages = [];
    let title;
    let host;
    const script = await readFile(
        new URL("../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js", import.meta.url),
        "utf8",
    );
    runInNewContext(script, {
        $: {
            GetContextPanel: () => context,
            Schedule: (delay, callback) => callbacks.push({ delay, callback }),
            CreatePanel: (_type, _parent, id) => {
                host = new Panel(id);
                host.SetURL = url => {
                    const hash = new URL(url).hash;
                    if (hash) messages.push(JSON.parse(decodeURIComponent(hash.slice(1))));
                };
                return host;
            },
            RegisterEventHandler: (_event, _panel, listener) => {
                title = (msg, sender = host) => listener(sender, `MV:${JSON.stringify(msg)}`);
            },
            DispatchEvent() {},
            Msg() {},
        },
    });

    const poll = () => callbacks.splice(callbacks.findIndex(item => item.delay === 0.25), 1)[0].callback();
    callbacks.shift().callback();
    title({ cmd: "bridge_ready", seq: 1 });
    assert.equal(messages.at(-1).clock_text, "12:34");
    assert.equal(messages.at(-1).spectating_hero_id, 19);
    assert.equal(messages.at(-1).spectating, "tovrust");

    clock.text = "12:35";
    poll();
    assert.equal(messages.at(-1).clock_text, "12:35");
});

test("Panorama ignores duplicate bridge_ready HTMLTitle re-emissions on SetURL hash updates", async () => {
    const clock = Object.assign(new Panel("GameTime"), { text: "05:00" });
    const topBar = new Panel("TopBar", [], [new Panel("", ["GameClock"], [clock])]);
    const context = new Panel("CitadelHudCombatLog");
    const root = new Panel("Hud", ["watching_broadcast"], [
        new Panel("", ["HudCore"], [topBar]),
        context,
    ]);
    const callbacks = [];
    const messages = [];
    const logs = [];
    let currentTitle = "MV_INIT";
    let emitRawTitle;
    let host;
    const script = await readFile(
        new URL("../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js", import.meta.url),
        "utf8",
    );
    runInNewContext(script, {
        $: {
            GetContextPanel: () => context,
            Schedule: (delay, callback) => callbacks.push({ delay, callback }),
            CreatePanel: (_type, _parent, id) => {
                host = new Panel(id);
                host.SetURL = url => {
                    const hash = new URL(url).hash;
                    if (hash) {
                        messages.push(JSON.parse(decodeURIComponent(hash.slice(1))));
                        // Simulate CEF/Panorama re-emitting the unchanged document.title on SetURL.
                        emitRawTitle(currentTitle);
                    }
                };
                return host;
            },
            RegisterEventHandler: (_event, _panel, listener) => {
                emitRawTitle = raw => {
                    currentTitle = raw;
                    listener(host, raw);
                };
            },
            DispatchEvent() {},
            Msg: line => logs.push(line),
        },
    });

    const poll = () => callbacks.splice(callbacks.findIndex(item => item.delay === 0.25), 1)[0].callback();
    callbacks.shift().callback();
    emitRawTitle(`MV:${JSON.stringify({ cmd: "bridge_ready", seq: 1, port: 47821 })}`);
    clock.text = "05:01";
    poll();
    clock.text = "05:02";
    poll();
    const connectLogs = logs.filter(line => line.includes("Connected to Multiviewer"));
    assert.equal(connectLogs.length, 1);
    assert.equal(messages.length, 3);

    // Full page reload emits MV_INIT then bridge_ready(seq=1) again and reconnects cleanly.
    emitRawTitle("MV_INIT");
    emitRawTitle(`MV:${JSON.stringify({ cmd: "bridge_ready", seq: 1, port: 47821 })}`);
    assert.equal(logs.filter(line => line.includes("Connected to Multiviewer")).length, 2);
});

test("Panorama reports left-to-right TopBar hero order (including Empty class and screen X positioning)", async () => {
    const mkCard = (heroId, name, hero, screenX = null, extraClasses = ["Empty"]) => {
        const children = [];
        if (heroId > 0) {
            children.push(Object.assign(new Panel("HeroBadge"), { heroid: heroId }));
        }
        const nameChildren = [];
        if (name) nameChildren.push(Object.assign(new Panel("", ["PlayerName"]), { text: name }));
        if (hero) nameChildren.push(Object.assign(new Panel("", ["HeroName"]), { text: hero }));
        if (nameChildren.length) children.push(new Panel("PlayerNameNWContainer", [], nameChildren));
        const card = new Panel("", extraClasses, children);
        if (screenX !== null) {
            card.GetPositionWithinWindow = () => ({ x: screenX, y: 0 });
        }
        return card;
    };
    const clock = Object.assign(new Panel("GameTime"), { text: "04:00" });
    // Live Panorama cards can carry "Empty" AND be positioned out of DOM order via x offset.
    const t2Cards = [
        mkCard(0, "CelestePlayer", "Celeste", 200, ["Empty"]),
        mkCard(0, "RemPlayer", "Rem", 100, ["Empty", "SpectatorTarget"]),
        mkCard(13, "HazePlayer", "Haze", 300, ["Empty"]),
    ];
    const t3Cards = [
        mkCard(2, "DynamoPlayer", "Dynamo", 900, ["Empty"]),
        mkCard(10, "ParadoxPlayer", "Paradox", 1000, ["Empty"]),
        mkCard(17, "TalonPlayer", "Grey Talon", 1100, ["Empty"]),
    ];
    const t2Container = new Panel("PlayersContainer", [], t2Cards);
    const t3Container = new Panel("PlayersContainer", [], t3Cards);
    const topBar = new Panel("TopBar", [], [
        new Panel("", ["GameClock"], [clock]),
        new Panel("TeamsContainer", [], [
            new Panel("TeamFriendly", ["team1"], [new Panel("PlayerContents", [], [t2Container])]),
            new Panel("TeamEnemy", ["team2"], [new Panel("PlayerContents", [], [t3Container])]),
        ]),
    ]);
    const context = new Panel("CitadelHudCombatLog");
    const root = new Panel("Hud", ["watching_broadcast"], [
        new Panel("", ["HudCore"], [topBar]),
        context,
    ]);
    const callbacks = [];
    const messages = [];
    let title;
    let host;
    const script = await readFile(
        new URL("../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js", import.meta.url),
        "utf8",
    );
    runInNewContext(script, {
        $: {
            GetContextPanel: () => context,
            Schedule: (delay, callback) => callbacks.push({ delay, callback }),
            CreatePanel: (_type, _parent, id) => {
                host = new Panel(id);
                host.SetURL = url => {
                    const hash = new URL(url).hash;
                    if (hash) messages.push(JSON.parse(decodeURIComponent(hash.slice(1))));
                };
                return host;
            },
            RegisterEventHandler: (_event, _panel, listener) => {
                title = (msg, sender = host) => listener(sender, `MV:${JSON.stringify(msg)}`);
            },
            DispatchEvent() {},
            Msg() {},
        },
    });

    const poll = () => callbacks.splice(callbacks.findIndex(item => item.delay === 0.25), 1)[0].callback();
    callbacks.shift().callback();
    title({ cmd: "bridge_ready", seq: 1 });
    // Rem (x=100) sorts BEFORE Celeste (x=200) despite being child index 1, and SpectatorTarget on "Empty" card works!
    assert.equal(messages.at(-1).spectating, "RemPlayer");
    assert.deepEqual(messages.at(-1).topbar_team2, [
        { id: 0, name: "RemPlayer", hero: "Rem" },
        { id: 0, name: "CelestePlayer", hero: "Celeste" },
        { id: 13, name: "HazePlayer", hero: "Haze" },
    ]);
    assert.deepEqual(messages.at(-1).topbar_team3, [
        { id: 2, name: "DynamoPlayer", hero: "Dynamo" },
        { id: 10, name: "ParadoxPlayer", hero: "Paradox" },
        { id: 17, name: "TalonPlayer", hero: "Grey Talon" },
    ]);

    // Lane swap moves screen X and pushes immediately even with unchanged clock.
    t2Cards[0].GetPositionWithinWindow = () => ({ x: 50, y: 0 });
    poll();
    assert.deepEqual(
        messages.at(-1).topbar_team2.map(e => e.name),
        ["CelestePlayer", "RemPlayer", "HazePlayer"],
    );

    // Without screen X (e.g. Street Brawl before layout), Street Brawl reverses TeamFriendly.
    for (const c of t2Cards) delete c.GetPositionWithinWindow;
    root.classes.add("gamemode_streetbrawl");
    poll();
    assert.deepEqual(
        messages.at(-1).topbar_team2.map(e => e.name),
        ["HazePlayer", "RemPlayer", "CelestePlayer"],
    );
});

