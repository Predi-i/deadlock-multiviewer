// Numerical single-listener reference. No device, content loading, networking,
// capture, or shipping hook. Input is mono PCM already at the session rate.
// A start is one recorded GUID generation, not one voice per visible camera.
import assert from 'node:assert/strict';

function vector(v) {
  assert(Array.isArray(v) && v.length === 3 && v.every(Number.isFinite));
  return v.slice();
}

function variant(id, count) {
  // Stable across seeks and unrelated calls, independent of file or actor names.
  let h = 2166136261;
  for (const byte of Buffer.from(id, 'utf8')) h = Math.imul(h ^ byte, 16777619);
  return (h >>> 0) % count;
}

const clamp = (x, lo, hi) => Math.max(lo, Math.min(hi, x));

export class ListenerProbe {
  #voices = new Map();
  #seen = new Set();
  #listener;
  #paused = false;
  #limit;
  #enabled;
  #clock = 0;
  #epoch = 0;

  constructor({enabled = false, limit = 16} = {}) {
    assert(Number.isInteger(limit) && limit >= 1 && limit <= 256);
    this.#limit = limit;
    this.#enabled = enabled === true;
  }
  get active() { return this.#voices.size; }
  get frame() { return this.#clock; }
  get epoch() { return this.#epoch; }
  seek(frame) {
    assert(Number.isSafeInteger(frame) && frame >= 0);
    this.#clock = frame;
    this.#voices.clear();
    this.#seen.clear();
    this.#epoch++;
  }
  listen(slot, origin, right) {
    assert(Number.isInteger(slot) && slot >= 0);
    const position = vector(origin);
    const axis = vector(right);
    const length = Math.hypot(...axis);
    assert(Number.isFinite(length) && length > 0);
    if (slot !== this.#listener?.slot) this.seek(this.#clock);
    this.#listener = {slot, position, right: axis.map(v => v / length)};
  }
  pause(value) {
    assert(typeof value === 'boolean');
    this.#paused = value;
  }
  start({slot, guid, generation, epoch, clips, source, reach, loop = false, priority = 0, gain = 1}) {
    if (!this.#enabled || !this.#listener || slot !== this.#listener.slot || epoch !== this.#epoch) return;
    assert(Number.isSafeInteger(guid) && guid >= 0 && Number.isSafeInteger(generation) && generation >= 0);
    const id = guid + ':' + generation;
    if (this.#seen.has(id)) return;
    assert(Array.isArray(clips) && clips.length > 0);
    assert(Number.isFinite(gain) && gain >= 0 && gain <= 1 && Number.isFinite(priority));
    const selected = variant(id, clips.length);
    const pcm = clips[selected];
    assert(pcm instanceof Float32Array && pcm.length && pcm.every(x => Number.isFinite(x) && Math.abs(x) <= 1));
    const position = source === null ? null : vector(source);
    if (position) assert(Number.isFinite(reach) && reach > 0);
    // Keep a finite replay segment. Do not silently evict duplicate tombstones.
    assert(this.#seen.size < 65536, 'segment bound; seek before replaying another segment');
    this.#seen.add(id);
    if (this.active >= this.#limit) {
      let weakest;
      for (const old of this.#voices.values()) {
        if (!weakest || old.priority < weakest.priority) weakest = old;
      }
      if (priority <= weakest.priority) return;
      this.#voices.delete(weakest.id);
    }
    const token = Object.freeze({id, epoch, selected});
    this.#voices.set(id, {id, pcm, position, reach, priority, loop, gain, cursor: 0, token});
    return token;
  }
  hasVoice(token) {
    return !!token && token.epoch === this.#epoch && this.#voices.get(token.id)?.token === token;
  }
  stop(token) {
    if (!this.hasVoice(token)) return false;
    return this.#voices.delete(token.id);
  }
  render(frames) {
    assert(Number.isInteger(frames) && frames >= 1 && frames <= 65536);
    const out = new Float32Array(frames * 2);
    if (this.#paused) return out;
    this.#clock += frames;
    if (!this.#enabled || !this.#listener) return out;
    const {position, right} = this.#listener;
    for (const v of this.#voices.values()) {
      let gain = v.gain, pan = 0;
      if (v.position) {
        const delta = v.position.map((x, i) => x - position[i]);
        const d = Math.hypot(...delta);
        assert(Number.isFinite(d));
        gain *= clamp(1 - d / v.reach, 0, 1);
        if (d) pan = clamp(delta.reduce((s, x, i) => s + x / d * right[i], 0), -1, 1);
      }
      const left = gain * Math.sqrt((1 - pan) / 2);
      const rightGain = gain * Math.sqrt((1 + pan) / 2);
      for (let i = 0; i < frames; i++) {
        const sample = v.pcm[v.cursor++];
        out[i * 2] += sample * left;
        out[i * 2 + 1] += sample * rightGain;
        if (v.cursor === v.pcm.length) {
          if (!v.loop) {
            this.#voices.delete(v.id);
            break;
          }
          v.cursor = 0;
        }
      }
    }
    return out.map(x => clamp(x, -1, 1));
  }
}
