import { readFileSync } from 'node:fs';

const axes = JSON.parse(readFileSync(new URL('./world-clip-roles.json', import.meta.url), 'utf8'));
const containsAny = (tokens, category) => tokens.some((t) => category.includes(t));

// Approximate loops only. Reject unknown modifiers; any actor prefix is allowed.
// Semantic axes and tie handling mirror scene/objectives/clips.rs.
function previewRole(tokens) {
  if (containsAny(tokens, axes.nonLoop) || containsAny(tokens, axes.nonForward)) return;
  const idle = tokens.includes('idle');
  const motion = axes.motion.filter((t) => tokens.includes(t));
  if (Number(idle) + motion.length !== 1) return;
  const activity = idle ? 'idle' : motion[0];
  const activityIndex = tokens.indexOf(activity);
  const phases = new Set();
  let variant = null;
  for (const [i, token] of tokens.entries()) {
    if (token === 'phase' || /^phase\d+$/.test(token)) {
      const phase = token === 'phase' ? tokens[i + 1] : token.slice(5);
      if (phase === 'one' || phase === '1') phases.add(1);
      else if (phase === 'two' || phase === '2') phases.add(2);
      else return;
      continue;
    }
    if (i <= activityIndex || tokens[i-1] === 'phase' || axes.neutral.includes(token)) continue;
    if (!/^\d+$/.test(token) || variant !== null || Number(token) > 65535) return;
    variant = Number(token);
  }
  if (phases.size > 1) return;
  const transformed = tokens.includes('transformed');
  if (transformed && phases.has(1)) return;
  const second = phases.has(2) || transformed;
  if (second && !idle) return;
  const role = idle ? (second ? 'phase2' : 'idle') : 'move';
  // Prefer confirmed phase, neutral targeting, primary motion, unsuffixed variant.
  const targeting = !tokens.includes('target') ? 1 :
    (containsAny(tokens, ['no', 'without']) ? 0 : 2);
  return { role, score: [Number(!phases.size), targeting, axes.motion.indexOf(activity),
    Number(!tokens.includes('primary')), variant ?? 0, Number(tokens.length !== 1)] };
}

function compare(a, b) {
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
}

export function classifyWorldClips(animations) {
  const result = {idle: [], move: [], phase2: []};
  const best = {};
  for (const role of Object.keys(axes.actions)) result[role] = [];
  animations.forEach(({name, extras}, index) => {
    if (!name || extras?.additive || extras?.additive_composed) return;
    const tokens = name.split('/').at(-1).toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
    if (containsAny(tokens, axes.reject)) return;
    for (const [role, terms] of Object.entries(axes.actions)) {
      if (containsAny(tokens, terms)) result[role].push(index);
    }
    const candidate = previewRole(tokens);
    if (!candidate) return;
    const {role, score} = candidate;
    score.push(Number(name.includes('/')));
    const order = best[role] ? compare(score, best[role]) : -1;
    if (order < 0) {
      best[role] = score;
      result[role] = [];
    }
    if (order <= 0) result[role].push(index);
  });
  return result;
}

export function previewClips(animations, roles = classifyWorldClips(animations)) {
  const selected = ['idle', 'move', 'phase2'].flatMap((key) =>
    roles[key].length === 1 ? [animations[roles[key][0]]] : []);
  return [...new Set(selected)];
}
