// Optional offline PCM prototype. No device, engine hook, file I/O or asset
// catalog. The caller must attest the chosen request and its audience.
import assert from 'node:assert/strict';
import {ListenerProbe} from './parity-listener.mjs';

export const families = Object.freeze(['weapon', 'impact', 'item', 'npc',
  'environment', 'announcer', 'music']);
const spatialFamilies = new Set(families.slice(0, 5));
// Leave arithmetic headroom for the difference and norm of two 3D points.
const point = p => Array.isArray(p) && p.length === 3 &&
  p.every(x => Number.isFinite(x) && Math.abs(x) <= Number.MAX_VALUE / 4);
const slot = i => Number.isInteger(i) && i >= 0 && i < 12;
const index = i => Number.isInteger(i) && i > 0 && i < 16384;
const serial = i => Number.isInteger(i) && i >= 0 && i < (1 << 17);
const exactActor = (a, b) => a && b && index(a.index) && serial(a.serial) &&
  a.index === b.index && a.serial === b.serial;

export class OfflineCueMixer {
  #probe;
  #manifest = new Map();
  #enabled;
  #slot;
  #rate;
  #paused = false;
  #generations = new Map();
  #actorVoices = new Map();
  constructor({enabled = false, sampleRate = 48000, assets = [], limit = 16} = {}) {
    assert(sampleRate === 48000 || sampleRate === 44100, 'unsupported offline rate');
    assert(Array.isArray(assets) && assets.length <= 64, 'asset catalog exceeds bound');
    this.#rate = sampleRate;
    this.#enabled = enabled === true;
    this.#probe = new ListenerProbe({enabled: this.#enabled, limit});
    let samples = 0;
    for (const asset of assets) {
      assert(typeof asset.key === 'string' && /^[a-z0-9._/-]{1,160}$/.test(asset.key));
      assert(!this.#manifest.has(asset.key) && asset.rate === this.#rate);
      assert(families.includes(asset.family) && Array.isArray(asset.clips) &&
        asset.clips.length > 0 && asset.clips.length <= 64);
      assert(typeof asset.loop === 'boolean' &&
        Number.isSafeInteger(asset.priority) && Number.isFinite(asset.gain) &&
        asset.gain >= 0 && asset.gain <= 1);
      const clips = asset.clips.map(clip => {
        assert(clip instanceof Float32Array && clip.length > 0 && clip.length <= 1_048_576 &&
          clip.every(x => Number.isFinite(x) && Math.abs(x) <= 1), 'invalid mono PCM');
        samples += clip.length;
        assert(samples <= 4_194_304, 'offline PCM budget exceeded');
        return clip.slice(); // immutable for this mix; no mutable source buffers
      });
      this.#manifest.set(asset.key, {...asset, clips});
    }
  }
  get epoch() { return this.#probe.epoch; }
  get frame() { return this.#probe.frame; }
  get active() { return this.#probe.active; }
  listen(i, origin, right) {
    assert(slot(i) && point(origin), 'invalid physical listener or origin');
    const before = this.epoch;
    this.#probe.listen(i, origin, right);
    if (this.epoch !== before) this.#forgetIdentities();
    this.#slot = i;
  }
  #forgetIdentities() {
    this.#generations.clear();
    this.#actorVoices.clear();
  }
  seek(frame) {
    this.#probe.seek(frame);
    this.#forgetIdentities();
  }
  pause(value) {
    this.#probe.pause(value);
    this.#paused = value;
  }
  stop(token) {
    this.#actorVoices.delete(token);
    return this.#probe.stop(token);
  }
  #pruneActors() {
    for (const [token, {actor, currentActor}] of this.#actorVoices) {
      if (!this.#probe.hasVoice(token)) this.#actorVoices.delete(token);
      else if (!exactActor(actor, currentActor(actor.index))) this.stop(token);
    }
  }
  render(frames) {
    assert(Number.isInteger(frames) && frames >= 1 && frames <= 65536 &&
      Number.isSafeInteger(this.frame + frames), 'invalid render interval');
    this.#pruneActors();
    return this.#probe.render(frames);
  }

  start(cue, currentActor = () => undefined) {
    if (!this.#enabled || this.#paused || this.#slot === undefined || cue.epoch !== this.epoch ||
        cue.frame !== this.frame || !Array.isArray(cue.audience) || cue.audience.length > 12 ||
        !cue.audience.every(slot) || !cue.audience.includes(this.#slot)) return undefined;
    const asset = this.#manifest.get(cue.asset);
    if (!asset || cue.family !== asset.family ||
        !Number.isSafeInteger(cue.guid) || cue.guid <= 0 ||
        !Number.isSafeInteger(cue.generation) || cue.generation < 0) return undefined;
    const previous = this.#generations.get(cue.guid);
    if (previous && cue.generation <= previous.generation) return undefined;
    let position = null;
    if (spatialFamilies.has(asset.family)) {
      if (!point(cue.position) || !Number.isFinite(cue.reach) || cue.reach <= 0 ||
          !(cue.source === 'world' || cue.source === 'actor')) return undefined;
      if (cue.source === 'actor' ? (!cue.actor || !index(cue.actor.index) ||
          !exactActor(cue.actor, currentActor(cue.actor.index))) : cue.actor !== undefined) return undefined;
      position = cue.position;
    } else if (cue.source !== 'nonspatial' || cue.position !== undefined || cue.actor !== undefined) {
      return undefined;
    }
    // Release an older generation at the accepted, observed GUID replacement
    // even if the new start cannot win the bounded voice budget.
    assert(previous || this.#generations.size < 65536, 'segment identity bound; seek before continuing');
    this.#pruneActors();
    if (previous?.token) this.stop(previous.token);
    const token = this.#probe.start({slot: this.#slot, guid: cue.guid, generation: cue.generation,
      epoch: cue.epoch, clips: asset.clips, source: position, reach: cue.reach,
      loop: asset.loop, priority: asset.priority, gain: asset.gain});
    this.#generations.set(cue.guid, {generation: cue.generation, token});
    if (token && cue.source === 'actor') this.#actorVoices.set(token,
      {actor: {index: cue.actor.index, serial: cue.actor.serial}, currentActor});
    return token;
  }
}
