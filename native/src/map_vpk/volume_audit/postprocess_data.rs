//! Authoring evidence only: neither an enabled parameter block nor its placement
//! proves activation, priority, exposure, or rendered pixels.
use super::{AuthoredFlag, authored_flag};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
};

const ASSET: &str = "postprocessing/basepostprocess_deadlock.vpost_c";
const MAX_RESOURCE_BYTES: usize = 2 * 1024 * 1024;
type Role = (&'static str, &'static str, &'static str);

// Exact field pairs from materialsystem2/PostProcessingResource_t.
const ROLES: &[Role] = &[
    ("tonemap", "m_bHasTonemapParams", "m_toneMapParams"),
    ("bloom", "m_bHasBloomParams", "m_bloomParams"),
    ("vignette", "m_bHasVignetteParams", "m_vignetteParams"),
    (
        "local_contrast",
        "m_bHasLocalContrastParams",
        "m_localConstrastParams",
    ),
    ("fog", "m_bHasFogScatteringParams", "m_fogScatteringParams"),
    (
        "local_exposure",
        "m_bHasLocalExposureParams",
        "m_localExposureParams",
    ),
    (
        "colour_correction",
        "m_bHasColorCorrection",
        "m_colorCorrectionVolumeData",
    ),
];

#[derive(Debug, PartialEq, Eq)]
enum PayloadShape {
    Missing,
    WrongType,
    Empty,
    Fields(usize),
    Table { bytes: usize, dim: u32 },
}

fn positive_dim(v: &KvValue) -> Option<u32> {
    let n = match v {
        KvValue::Int(n) => u32::try_from(*n).ok()?,
        KvValue::UInt(n) => u32::try_from(*n).ok()?,
        _ => return None,
    };
    (n > 0).then_some(n)
}

fn payload_shape(payload: &KvValue, role: Role) -> PayloadShape {
    let (label, _, field) = role;
    let Some(value) = payload.get(field) else {
        return PayloadShape::Missing;
    };
    if label == "colour_correction" {
        return match value {
            KvValue::Binary(bytes) if bytes.is_empty() => PayloadShape::Empty,
            KvValue::Binary(bytes) => payload
                .get("m_nColorCorrectionVolumeDim")
                .and_then(positive_dim)
                .map_or(PayloadShape::WrongType, |dim| PayloadShape::Table {
                    bytes: bytes.len(),
                    dim,
                }),
            _ => PayloadShape::WrongType,
        };
    }
    match value {
        KvValue::Object(fields) if fields.is_empty() => PayloadShape::Empty,
        KvValue::Object(fields) => PayloadShape::Fields(fields.len()),
        _ => PayloadShape::WrongType,
    }
}

fn scoped_resource(root: &KvValue) -> Result<&KvValue, &'static str> {
    let KvValue::Object(fields) = root else {
        return Err("DATA root is not an object");
    };
    let has_authored_pair = |value: &KvValue| {
        ROLES
            .iter()
            .any(|&(_, flag, field)| value.get(flag).is_some() && value.get(field).is_some())
    };
    let mut candidates = std::iter::once(root)
        .chain(fields.values())
        .filter(|value| has_authored_pair(value));
    let found = candidates
        .next()
        .ok_or("no scoped postprocess field pair")?;
    if candidates.next().is_some() {
        return Err("ambiguous postprocess scope");
    }
    Ok(found)
}

fn finite_number(v: &KvValue) -> Option<f64> {
    let n = match v {
        KvValue::Float(n) => *n,
        KvValue::Int(n) => *n as f64,
        KvValue::UInt(n) => *n as f64,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

#[test]
fn postprocess_shape_never_promotes_disabled_empty_or_split_scopes() {
    fn object(entries: &[(&str, KvValue)]) -> KvValue {
        KvValue::Object(
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }
    let params = object(&[("m_flBloomStrength", KvValue::Float(2.))]);
    let declared = object(&[
        ("m_bHasBloomParams", KvValue::Bool(false)),
        ("m_bloomParams", params.clone()),
        ("m_bHasColorCorrection", KvValue::Bool(true)),
        (
            "m_colorCorrectionVolumeData",
            KvValue::Binary(vec![1, 2, 3]),
        ),
        ("m_nColorCorrectionVolumeDim", KvValue::Int(2)),
    ]);
    let wrapped = object(&[("container", declared.clone())]);
    let found = scoped_resource(&wrapped).unwrap();
    assert_eq!(
        authored_flag(found.get("m_bHasBloomParams")),
        AuthoredFlag::False
    );
    assert_eq!(payload_shape(found, ROLES[1]), PayloadShape::Fields(1));
    assert_eq!(
        payload_shape(found, ROLES[6]),
        PayloadShape::Table { bytes: 3, dim: 2 }
    );

    let split = object(&[
        ("m_bHasBloomParams", KvValue::Bool(true)),
        ("container", object(&[("m_bloomParams", params)])),
    ]);
    assert!(scoped_resource(&split).is_err());
    let ambiguous = object(&[("a", declared.clone()), ("b", declared)]);
    assert!(scoped_resource(&ambiguous).is_err());
    let empty = object(&[
        ("m_bHasBloomParams", KvValue::Bool(true)),
        ("m_bloomParams", object(&[])),
    ]);
    assert_eq!(
        payload_shape(scoped_resource(&empty).unwrap(), ROLES[1]),
        PayloadShape::Empty
    );
    assert_eq!(finite_number(&KvValue::Float(f64::NAN)), None);
}

#[test]
#[ignore = "one mounted Midtown postprocess settings DATA resource only, no rendering or writes"]
fn mounted_base_postprocess_has_typed_authored_data() {
    let pak = crate::vpk::shared_pak01().expect("installed Citadel archive");
    // All five current Midtown placements reference this one resource.
    // The pinned Midtown tree has no VPOST entry; use the known paired archives.
    let (mount, bytes) = if pak.contains_entry(ASSET) {
        (
            "citadel",
            pak.extract_entry(ASSET).expect("exact Citadel VPOST"),
        )
    } else {
        let core = crate::vpk::shared_core_pak01().expect("installed Core archive");
        ("core", core.extract_entry(ASSET).expect("exact Core VPOST"))
    };
    assert!(
        bytes.len() <= MAX_RESOURCE_BYTES,
        "unsupported settings payload length"
    );
    let resource = Resource::parse(bytes).expect("parse exact VPOST resource");
    let data = resource.block_bytes("DATA").expect("VPOST DATA");
    let root = kv3::parse(data).expect("VPOST DATA KV3");
    let payload = scoped_resource(&root).expect("unique exact postprocess field pairs");
    let mut declared_typed = 0;
    for &role in ROLES {
        let (label, flag, _) = role;
        let authored = authored_flag(payload.get(flag));
        let shape = payload_shape(payload, role);
        if authored == AuthoredFlag::True
            && matches!(&shape, PayloadShape::Fields(_) | PayloadShape::Table { .. })
        {
            declared_typed += 1;
        }
        eprintln!("[VPOST_DATA] {label} authored_flag={authored:?} payload={shape:?}");
    }
    assert!(declared_typed > 0, "no declared typed postprocess block");
    // Compare authored scalars without treating absent fields as zero, defaults,
    // a known transfer function or an enabled render pass.
    for (field, scalar) in [
        ("m_toneMapParams", "m_flExposureBias"),
        ("m_toneMapParams", "m_flWhitePoint"),
        ("m_bloomParams", "m_flBloomStrength"),
        ("m_localExposureParams", "m_fShadowOffsetEV"),
    ] {
        if let Some(raw) = payload.get(field).and_then(|block| block.get(scalar)) {
            eprintln!("[VPOST_SCALAR] {field}.{scalar}={:?}", finite_number(raw));
        }
    }
    eprintln!(
        "[VPOST_MOUNT] asset={ASSET} mount={mount} data_bytes={} declared_typed={declared_typed}",
        data.len()
    );
}
