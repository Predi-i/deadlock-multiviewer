import { readFile } from 'node:fs/promises';
import { join } from 'node:path';

function sprite(graph, renderer) {
  const texture = renderer.m_vecTexturesInput?.[0]?.m_hTexture ?? renderer.m_hTexture;
  if (!texture?.endsWith('.vtex')) return;
  const size = graph.m_Initializers?.find((op) =>
    op._class === 'C_INIT_InitFloat' && !op.m_bDisableOperator && (op.m_nOutputField ?? 0) === 0);
  const radius = size?.m_InputValue?.m_flLiteralValue ?? graph.m_flConstantRadius ?? 8;
  return {
    kind: 'sprite', texture, radius: Number.isFinite(radius) && radius > 0 ? radius : 8,
    tint: graph.m_ConstantColor ?? [255, 255, 255, 255],
    additive: renderer.m_nOutputBlendMode === 'PARTICLE_OUTPUT_BLEND_MODE_ADD',
  };
}

export async function* visualCandidates(compiled, root) {
  const queue = [{ source: root, depth: 0 }];
  const seen = new Set();
  const candidates = [];
  for (const { source, depth } of queue) {
    if (seen.has(source)) continue;
    seen.add(source);
    let graph;
    try {
      graph = JSON.parse(await readFile(join(compiled, `${source}.json`), 'utf8'));
    } catch (error) {
      if (error.code === 'ENOENT') continue;
      throw error;
    }
    if (graph.m_bScreenSpaceEffect) continue;
    for (const child of graph.m_Children ?? []) {
      if (!child.m_bDisableChild && !child.m_bEndCap && child.m_ChildRef?.endsWith('.vpcf')) {
        queue.push({ source: child.m_ChildRef, depth: depth + 1 });
      }
    }
    const anchored = graph.m_Operators?.some((op) => !op.m_bDisableOperator
      && ['C_OP_PositionLock', 'C_OP_SetToCP'].includes(op._class));
    for (const renderer of graph.m_Renderers ?? []) {
      if (renderer.m_bDisableOperator || renderer.m_bOnlyRenderInEffectsBloomPass) continue;
      if (renderer._class === 'C_OP_RenderModels') {
        const models = renderer.m_ModelList?.filter(({ m_model }) => m_model?.endsWith('.vmdl'));
        if (models?.length === 1) {
          candidates.push({ score: (anchored ? 30 : 15) - depth,
            visual: { kind: 'model', source: models[0].m_model } });
        }
      } else if (renderer._class === 'C_OP_RenderSprites' && !renderer.m_bRefract) {
        const visual = sprite(graph, renderer);
        if (visual) candidates.push({ score: (anchored ? 10 : 0) - depth, visual });
      }
    }
  }
  for (const { visual } of candidates.sort((a, b) => b.score - a.score)) yield visual;
}
