use super::*;
use crate::{
    content::particle_programs::{Emission, StreamLayer, StreamShape},
    ingest::source2::particles::{Bind, Create, Destroy},
    match_state::particles::Placement,
};
use haste::valveprotos::common::CMsgVector;

fn stream(shape: StreamShape, duration: Option<f32>) -> ParticleStreams {
    ParticleStreams::new(
        [(
            1,
            vec![StreamLayer {
                layer: 0,
                shape,
                emission: Emission::Continuous {
                    per_tick: 1.,
                    duration,
                },
                delay: 0.,
                lifetime: 4.,
                max_live: 32,
                attached_only: false,
                writes: Default::default(),
            }]
            .into(),
        )]
        .into(),
    )
}

fn sprite(point: u8, locked: bool) -> StreamShape {
    StreamShape::Sprite {
        point,
        offset: [0.; 3],
        locked,
    }
}

fn packet(kind: i32) -> ParticleMessage {
    let mut packet = ParticleMessage::default();
    packet.kind = kind;
    packet.index = Some(12);
    packet
}

fn create(owner: u32) -> ParticleMessage {
    let mut packet = packet(0);
    packet.create = Some(Create {
        resource: 1,
        owner: Some(owner),
        attach_type: Some(1),
    });
    packet
}

fn binding(point: i32, handle: u32, mode: i32, x: Option<f32>) -> ParticleMessage {
    let mut packet = packet(5);
    packet.bind = Some(Bind {
        point,
        handle: Some(handle),
        attach_type: Some(mode),
        fallback: x.map(|x| CMsgVector {
            x: Some(x),
            ..Default::default()
        }),
        offset_position: None,
    });
    packet
}

fn samples(
    stream: &mut ParticleStreams,
    tick: i32,
    at: impl FnMut(u32) -> Option<[f32; 3]>,
) -> Vec<ParticleCue> {
    let mut output = Vec::new();
    stream.sample(tick, at, &mut output);
    output
}

fn sprite_origins(cues: &[ParticleCue]) -> Vec<(i32, f32)> {
    cues.iter()
        .map(|cue| match cue.placement {
            Placement::EmittedSprites {
                origin, count: 1, ..
            } => (cue.start_tick, origin[0]),
            other => panic!("Expected one sprite, got {other:?}"),
        })
        .collect()
}

#[test]
fn a_sampled_attachment_follows_and_missing_sockets_are_silent() {
    for (locked, old_x) in [(false, 44.), (true, 54.)] {
        let mut stream = stream(sprite(1, locked), None);
        stream.apply(16, &create(10));
        stream.apply(16, &binding(1, 10, 5, None));
        assert!(samples(&mut stream, 16, |_| Some([30., 0., 0.])).is_empty());

        stream.apply(17, &binding(1, 10, 5, Some(44.)));
        assert_eq!(
            sprite_origins(&samples(&mut stream, 17, |_| Some([30., 0., 0.]))),
            [(17, 44.)]
        );
        assert_eq!(
            sprite_origins(&samples(&mut stream, 18, |_| Some([40., 0., 0.]))),
            [(18, 54.), (17, old_x)]
        );
        stream.entity_deleted(10);
        let after_delete = samples(&mut stream, 19, |_| Some([120., 0., 0.]));
        assert_eq!(sprite_origins(&after_delete), [(18, 54.), (17, old_x)]);
    }
}

#[test]
fn released_finite_emission_keeps_its_binding_when_index_is_reused() {
    let mut stream = stream(sprite(0, false), Some(3.));
    stream.apply(20, &create(10));
    let origins = |handle| Some([handle as f32, 0., 0.]);
    assert_eq!(
        sprite_origins(&samples(&mut stream, 20, origins)),
        [(20, 10.)]
    );
    stream.apply(21, &packet(9));
    stream.apply(21, &create(50));
    assert_eq!(
        sprite_origins(&samples(&mut stream, 21, origins)),
        [(21, 50.), (21, 10.), (20, 10.)]
    );
    let mut stop = packet(7);
    stop.destroy = Some(Destroy { immediate: true });
    stream.apply(22, &stop);
    assert_eq!(
        sprite_origins(&samples(&mut stream, 22, origins)),
        [(22, 10.), (21, 10.), (20, 10.)]
    );
    assert!(samples(&mut stream, 26, origins).is_empty());
}

#[test]
fn continuous_rope_uses_both_current_endpoints() {
    let mut stream = stream(StreamShape::Rope([0, 1]), None);
    stream.apply(30, &create(10));
    stream.apply(30, &binding(1, 20, 1, None));
    let first = [[10., 0., 0.], [20., 0., 0.]];
    for (tick, offset) in [(30, 0.), (31, 5.)] {
        let samples = samples(&mut stream, tick, |h| Some([h as f32 + offset, 0., 0.]));
        let [cue] = samples.as_slice() else {
            panic!("Expected one rope")
        };
        assert!(
            matches!(cue.placement, Placement::TrackedRope { layer: 0, endpoints }
            if endpoints[0][0] == first[0][0] + offset && endpoints[1][0] == first[1][0] + offset)
        );
    }
    stream.apply(32, &packet(9));
    let tail = samples(&mut stream, 32, |h| Some([h as f32, 0., 0.]));
    assert!(
        matches!(tail[0].placement, Placement::TrackedRope { endpoints, .. } if endpoints == [[15., 0., 0.], [25., 0., 0.]])
    );
    assert!(samples(&mut stream, 34, |_| None).is_empty());
}
