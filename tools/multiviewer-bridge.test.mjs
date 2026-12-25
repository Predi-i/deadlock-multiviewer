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
