# Static contact evidence

C06 provides scene-space position, nearest segment distance and a geometric normal through a read-only query on the existing camera proxy. Trace consumers can borrow the same CameraClip; the scene tracer already does. Static contact uses a closed, two-sided segment with the normal facing the source. It does not change the camera ray's near-distance rule or sphere clearance path.

The saved Midtown DLC2 proof keeps the exact 27 f32 words from the floor, wall and incline faces at rows 1324, 1764 and 835. The original fixture contains 2,204,191 triangles; only its 147,464-byte prefix was needed to identify these records. The test repacks just those words for the existing decoder, not a substitute cache. The test checks a 0.25-metre hit from each side with the expected normals, no surface identity, and the original 0.10-metre camera stop for that chosen argument. The independent recheck recovered the three points and normals from the raw words; SHA-256 of the 116-byte repack starts with 5e37b262.

Synthetic controls cover edge, trim, nearest of two faces, inside a thin closed shell, both exits, shallow-angle crossing, parallel miss, zero-length and invalid segments. An independent endpoint test includes a wall in front of the intended support. The P22 headless group ran all four static contact tests and the endpoint control without a viewer or a full cache read.

`cargo test --offline --locked --bins static_contact_ -- --nocapture --test-threads=1`

**Surface handoff to D, E and F:** DLC2 stores just three XYZ vertices per triangle. Its returned surface is unknown; floor orientation, colour, visual material and nearby names cannot establish a material ID. A later exact authored surface mapping can extend the same query without giving unverified proxy results to gameplay. Dynamic objects, water, masks, real impact effects and recorded camera output are not covered by this check.
