use super::*;

fn quad_shape() -> String {
    "SIMISA@@@@@@@@@@JINX0T1t______\n\
shape ( \"Test box\"\n\
  points ( 4 0 0 0  2 0 0  2 1 0  0 1 0 )\n\
  image_names ( 1 \"brick.ace\" )\n\
  primitives ( 1\n\
    indexed_trilist ( 0 0 vertex_idxs ( 6 0 1 2 0 2 3 )             tex_idxs ( 1 0 ) )\n\
  )\n\
)\n"
    .to_string()
}

#[test]
fn parses_points_images_and_triangles() {
    let shape = parse_shape(&quad_shape(), "test.s").unwrap();
    assert_eq!(shape.positions.len(), 4);
    assert_eq!(shape.triangle_count(), 2);
    assert_eq!(shape.indices, vec![0, 1, 2, 0, 2, 3]);
    assert_eq!(shape.images, vec!["brick.ace".to_string()]);
    assert_eq!(shape.tri_material, vec![Some(0), Some(0)]);
    assert_eq!(shape.uvs.len(), 4);
}

#[test]
fn structured_text_shape_applies_matrix_hierarchy() {
    let text = "SIMISA@@@@@@@@@@JINX0T1t______\n\
shape ( \"Test loco\"\n\
  matrices ( 3\n\
    matrix BODY ( 1 0 0 0 1 0 0 0 1 0 0 0 )\n\
    matrix BOGIE1 ( 1 0 0 0 1 0 0 0 1 0 0 2 )\n\
    matrix BOGIE11 ( 0 0 1 0 1 0 -1 0 0 0 0 0 )\n\
  )\n\
  hierarchy ( 3 -1 0 1 )\n\
  images ( 1 image ( \"loco.ace\" ) )\n\
  textures ( 1 texture ( 0 0 -3 ff000000 ) )\n\
  vtx_states ( 3\n\
    vtx_state ( 000000ff 0 0 00000000 )\n\
    vtx_state ( 000000ff 1 0 00000000 )\n\
    vtx_state ( 000000ff 2 0 00000000 )\n\
  )\n\
  prim_states ( 2\n\
    prim_state ( 000000ff 0 0 0 1.0 00000000 1 tex_idxs ( 1 0 ) )\n\
    prim_state ( 000000ff 0 0 1 1.0 00000000 1 tex_idxs ( 1 0 ) )\n\
  )\n\
  lod_controls ( 1 lod_control ( distance_levels ( 1 distance_level (\n\
    sub_objects ( 1 sub_object (\n\
      vertices ( 9\n\
        vertex ( 0 0 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 1 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 2 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 3 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 0 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 1 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 2 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 0 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
        vertex ( 0 3 0 00000000 00000000 vertex_uvs ( 1 0 ) )\n\
      )\n\
      primitives ( 2\n\
        prim_state_idx ( 0 )\n\
        indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 2 ) )\n\
        prim_state_idx ( 1 )\n\
        indexed_trilist ( 0 0 vertex_idxs ( 3 6 7 8 ) )\n\
      )\n\
    ) ) ) ) ) )\n\
  points ( 4 0 0 0  1 0 0  0 1 0  0 0 1 )\n\
  normals ( 4 0 0 1  0 0 1  0 0 1  0 0 1 )\n\
  uv_points ( 4 0 0  1 0  1 1  0 1 )\n\
)\n";
    let shape = parse_shape(text, "loco.s").unwrap();
    assert_eq!(shape.images, vec!["loco.ace".to_string()]);
    assert_eq!(shape.triangle_count(), 2);
    assert_eq!(shape.tri_matrix, vec![0, 1]);
    assert_eq!(
        shape.matrix_names,
        vec![
            Some("BODY".to_string()),
            Some("BOGIE1".to_string()),
            Some("BOGIE11".to_string())
        ]
    );
    assert_eq!(shape.matrix_parents, vec![-1, 0, 1]);
    assert!((shape.matrix_translations[1][2] - 2.0).abs() < 1e-6);
    // The BOGIE11 child inherits BOGIE1's translation, keeps its own rotation.
    assert!((shape.matrix_translations[2][2] - 2.0).abs() < 1e-6);
    assert!(
        (shape.positions[5][2] - 3.0).abs() < 1e-6,
        "{:?}",
        shape.positions[5]
    );
    assert!((shape.matrix_rotations[1][3] - 1.0).abs() < 1e-4);
    assert!((shape.matrix_rotations[2][3].abs() - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
}

#[test]
fn broken_shapes_give_a_reason() {
    assert!(parse_shape("shape ( \"empty\" )", "a.s").is_err());
    let bad = "shape ( points ( 3 0 0 0 1 0 0 1 1 0 ) primitives ( 1 indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 9 ) ) ) )";
    let error = parse_shape(bad, "bad.s").unwrap_err();
    assert!(error.contains("outside"), "{error}");
}

#[test]
fn ppm_texture_is_decoded_only_when_marked_cc0() {
    let ppm = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";
    let (w, h, pixels) = parse_ppm(ppm).unwrap();
    assert_eq!((w, h, pixels.len()), (2, 1, 8));
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);

    let dir = std::env::temp_dir().join(format!("lts_shape_tex_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::write(dir.join("textures/brick.ppm"), ppm).unwrap();
    // Without the CC0 marker the texture is not used.
    assert!(load_cc0_texture(&dir, "brick.ace").is_none());
    std::fs::write(dir.join("textures/CC0.txt"), "CC0 1.0\n").unwrap();
    assert!(load_cc0_texture(&dir, "brick.ace").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dds_and_ace_textures_decode_and_report_unsupported_files() {
    // A 4x4 DXT1 DDS: white colour 0, black colour 1, all indexes 0.
    let mut dds = vec![0u8; 128];
    dds[0..4].copy_from_slice(b"DDS ");
    dds[12..16].copy_from_slice(&4u32.to_le_bytes());
    dds[16..20].copy_from_slice(&4u32.to_le_bytes());
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    let (w, h, pixels) = parse_dds(&dds).unwrap();
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
    // DXT5 with alpha 0: a 4x4 block, alpha endpoints 0 and 0.
    let mut dds5 = vec![0u8; 128];
    dds5[0..4].copy_from_slice(b"DDS ");
    dds5[12..16].copy_from_slice(&4u32.to_le_bytes());
    dds5[16..20].copy_from_slice(&4u32.to_le_bytes());
    dds5[84..88].copy_from_slice(b"DXT5");
    dds5.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0]);
    let (_, _, pixels) = parse_dds(&dds5).unwrap();
    assert_eq!(pixels[3], 0);
    assert!(parse_dds(b"not a dds file at all").is_err());

    // A raw ACE header with RawData and one DXT1 block (F800 = red).
    let mut ace = vec![0u8; 160];
    ace[0..4].copy_from_slice(&1u32.to_le_bytes());
    ace[4..8].copy_from_slice(&0x10u32.to_le_bytes());
    ace[8..12].copy_from_slice(&4u32.to_le_bytes());
    ace[12..16].copy_from_slice(&4u32.to_le_bytes());
    ace[16..20].copy_from_slice(&0x12u32.to_le_bytes());
    // 152-byte header, then a 4-byte mip offset table, then the payload length.
    ace[156..160].copy_from_slice(&8u32.to_le_bytes());
    ace.extend_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    let (w, h, pixels) = parse_ace(&ace).unwrap();
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    // A compressed SIMISA@F wrapper around the same ACE body.
    let compressed = compressed_simisa(&ace);
    let (w, h, pixels) = parse_ace(&compressed).unwrap();
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    // A plain SIMISA@@ wrapper.
    let mut plain = Vec::from(*b"SIMISA@@@@@@@@@@");
    plain.extend_from_slice(&ace);
    let (_, _, pixels) = parse_ace(&plain).unwrap();
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    // Unsupported surface formats and broken compression give a reason.
    let mut bad = ace.clone();
    bad[16..20].copy_from_slice(&0x99u32.to_le_bytes());
    assert!(parse_ace(&bad).unwrap_err().contains("not supported"));
    let broken = b"SIMISA@F\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
    assert!(parse_ace(broken).is_err());
}

fn compressed_simisa(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::from(*b"SIMISA@F");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(b"@@@@");
    out.extend_from_slice(&crate::openrails::simisa::zlib_stored(body));
    out
}

fn ace_header(
    width: u32,
    height: u32,
    format: u32,
    options: u32,
    channels: &[(u8, u8)],
) -> Vec<u8> {
    let mut body = vec![0u8; 152];
    body[0..4].copy_from_slice(&1u32.to_le_bytes());
    body[4..8].copy_from_slice(&options.to_le_bytes());
    body[8..12].copy_from_slice(&width.to_le_bytes());
    body[12..16].copy_from_slice(&height.to_le_bytes());
    body[16..20].copy_from_slice(&format.to_le_bytes());
    body[20..24].copy_from_slice(&(channels.len() as u32).to_le_bytes());
    for (size, kind) in channels {
        // OpenRails stores each channel as two 64-bit values: size and type.
        let mut entry = [0u8; 16];
        entry[0] = *size;
        entry[8] = *kind;
        body.extend_from_slice(&entry);
    }
    body
}

#[test]
fn ace_structured_channels_and_other_surface_formats_decode() {
    // Structured (non-raw) ACE: 4x4, RGBA channels 8 bits each, no mipmaps.
    let mut body = ace_header(4, 4, 0, 0, &[(8, 3), (8, 4), (8, 5), (8, 6)]);
    body.extend_from_slice(&[0u8; 16]); // scanline offset table: 4 rows x 4 bytes
    for _ in 0..4 {
        body.extend_from_slice(&[10, 11, 12, 13]); // red
        body.extend_from_slice(&[20, 21, 22, 23]); // green
        body.extend_from_slice(&[30, 31, 32, 33]); // blue
        body.extend_from_slice(&[40, 41, 42, 43]); // alpha
    }
    let (w, h, pixels) = parse_ace(&body).unwrap();
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[10, 20, 30, 40]);
    assert_eq!(&pixels[4..8], &[11, 21, 31, 41]);
    assert_eq!(&pixels[60..64], &[13, 23, 33, 43]);

    // Raw BGR565: red = 0xF800, green = 0x07E0, blue = 0x001F.
    let mut body = ace_header(4, 4, 0x0E, 0x10, &[]);
    body.extend_from_slice(&[0u8; 4]); // mip offset table
    body.extend_from_slice(&32u32.to_le_bytes()); // payload length
    for _ in 0..16 {
        body.extend_from_slice(&0x07E0u16.to_le_bytes());
    }
    let (_, _, pixels) = parse_ace(&body).unwrap();
    assert_eq!(&pixels[0..4], &[0, 255, 0, 255]);

    // Raw DXT3: full white colour block and full alpha nibbles.
    let mut body = ace_header(4, 4, 0x14, 0x10, &[]);
    body.extend_from_slice(&[0u8; 4]);
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&[0xFF; 8]);
    body.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0]);
    let (_, _, pixels) = parse_ace(&body).unwrap();
    assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
}

#[test]
fn png_texture_decodes() {
    // 2x1 RGBA PNG: red pixel, green pixel, filter 0.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = kind.to_vec();
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
        out
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&2u32.to_be_bytes());
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let raw = [0u8, 255, 0, 0, 255, 0, 255, 0, 255];
    let mut png = Vec::from(*b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(
        b"IDAT",
        &crate::openrails::simisa::zlib_stored(&raw),
    ));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    let (w, h, pixels) = parse_png(&png).unwrap();
    assert_eq!((w, h), (2, 1));
    assert_eq!(pixels, vec![255, 0, 0, 255, 0, 255, 0, 255]);
    assert!(parse_png(b"not a png").is_err());
}

// --- Synthetic binary SIMISA shape ---------------------------------------

fn bin_block(id: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&((1 + body.len()) as u32).to_le_bytes());
    out.push(0); // label length
    out.extend_from_slice(body);
    out
}

fn bin_block_list(id: u16, items: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&(items.len() as i32).to_le_bytes());
    for item in items {
        body.extend_from_slice(item);
    }
    bin_block(id, &body)
}

fn bin_f32s(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn bin_i32s(values: &[i32]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Build a binary `.s` shape: a quad at x = 10..11 (matrix translation),
/// image `brick.ace`, one material, two triangles.
fn binary_quad_shape() -> Vec<u8> {
    let points = bin_block_list(
        7,
        &[
            bin_block(2, &bin_f32s(&[0.0, 0.0, 0.0])),
            bin_block(2, &bin_f32s(&[1.0, 0.0, 0.0])),
            bin_block(2, &bin_f32s(&[1.0, 1.0, 0.0])),
            bin_block(2, &bin_f32s(&[0.0, 1.0, 0.0])),
        ],
    );
    let uv_points = bin_block_list(
        9,
        &[
            bin_block(8, &bin_f32s(&[0.0, 0.0])),
            bin_block(8, &bin_f32s(&[1.0, 0.0])),
            bin_block(8, &bin_f32s(&[1.0, 1.0])),
            bin_block(8, &bin_f32s(&[0.0, 1.0])),
        ],
    );
    let normals = bin_block_list(5, &[bin_block(3, &bin_f32s(&[0.0, 0.0, 1.0]))]);
    let matrix = bin_block(
        65,
        &bin_f32s(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 10.0, 0.0, 0.0]),
    );
    let matrices = bin_block_list(66, &[matrix]);
    let image_name = "brick.ace";
    let mut image_body = (image_name.encode_utf16().count() as u16)
        .to_le_bytes()
        .to_vec();
    for unit in image_name.encode_utf16() {
        image_body.extend_from_slice(&unit.to_le_bytes());
    }
    let images = bin_block_list(14, &[bin_block(13, &image_body)]);
    let mut texture_body = bin_i32s(&[0, 0]);
    texture_body.extend_from_slice(&bin_f32s(&[-3.0]));
    texture_body.extend_from_slice(&0xff00_0000u32.to_le_bytes());
    let textures = bin_block_list(16, &[bin_block(15, &texture_body)]);
    let vtx_states = bin_block_list(
        47,
        &[bin_block(46, &{
            let mut b = bin_i32s(&[0, 0, -5, 0]);
            b.extend_from_slice(&2u32.to_le_bytes());
            b
        })],
    );
    let prim_states = bin_block_list(
        55,
        &[bin_block(54, &{
            let mut b = bin_i32s(&[0, 0]);
            b.extend_from_slice(&bin_block(61, &bin_i32s(&[1, 0])));
            b.extend_from_slice(&bin_f32s(&[0.0]));
            b.extend_from_slice(&bin_i32s(&[0, 0, 0, 1]));
            b
        })],
    );
    let geometry_nodes = bin_block_list(
        42,
        &[bin_block(43, &{
            let mut g = vec![0u8; 20];
            g.extend_from_slice(&bin_block(45, &bin_i32s(&[1, 0, 0])));
            g
        })],
    );
    let mut geometry_info_body = vec![0u8; 40];
    geometry_info_body.extend_from_slice(&geometry_nodes);
    geometry_info_body.extend_from_slice(&bin_block(44, &bin_i32s(&[1, 0])));
    let geometry_info = bin_block(41, &geometry_info_body);
    let mut header_body = vec![0u8; 20];
    header_body.extend_from_slice(&geometry_info);
    let sub_object_header = bin_block(40, &header_body);
    let vertices = bin_block_list(
        50,
        &(0..4)
            .map(|i| {
                let mut b = bin_i32s(&[0, i as i32, 0]);
                b.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
                b.extend_from_slice(&0xff00_0000u32.to_le_bytes());
                b.extend_from_slice(&bin_block(49, &bin_i32s(&[1, i as i32])));
                bin_block(48, &b)
            })
            .collect::<Vec<_>>(),
    );
    let vertex_sets = bin_block_list(52, &[]);
    let trilist = bin_block(60, &{
        let mut b = bin_block(63, &bin_i32s(&[6, 0, 1, 2, 0, 2, 3]));
        b.extend_from_slice(&bin_block(6, &bin_i32s(&[0])));
        b.extend_from_slice(&bin_block(64, &bin_i32s(&[0])));
        b
    });
    let primitives = bin_block_list(53, &[bin_block(56, &bin_i32s(&[0])), trilist]);
    let sub_object = bin_block(39, &{
        let mut b = sub_object_header;
        b.extend_from_slice(&vertices);
        b.extend_from_slice(&vertex_sets);
        b.extend_from_slice(&primitives);
        b
    });
    let sub_objects = bin_block_list(38, &[sub_object]);
    let mut level_header_body = bin_block(35, &bin_f32s(&[100.0]));
    level_header_body.extend_from_slice(&bin_block(67, &bin_i32s(&[1, -1])));
    let distance_level = bin_block(37, &{
        let mut b = bin_block(34, &level_header_body);
        b.extend_from_slice(&sub_objects);
        b
    });
    let distance_levels = bin_block_list(36, &[distance_level]);
    let lod_control = bin_block(32, &{
        let mut b = bin_block(33, &bin_i32s(&[0]));
        b.extend_from_slice(&distance_levels);
        b
    });
    let lod_controls = bin_block_list(31, &[lod_control]);
    let shape_body = {
        let mut b = bin_block(70, &bin_i32s(&[0]));
        b.extend_from_slice(&bin_block_list(68, &[]));
        b.extend_from_slice(&bin_block_list(72, &[]));
        b.extend_from_slice(&bin_block_list(74, &[]));
        b.extend_from_slice(&points);
        b.extend_from_slice(&uv_points);
        b.extend_from_slice(&normals);
        b.extend_from_slice(&bin_block_list(76, &[]));
        b.extend_from_slice(&bin_block_list(11, &[]));
        b.extend_from_slice(&matrices);
        b.extend_from_slice(&images);
        b.extend_from_slice(&textures);
        b.extend_from_slice(&bin_block_list(18, &[]));
        b.extend_from_slice(&bin_block_list(79, &[]));
        b.extend_from_slice(&vtx_states);
        b.extend_from_slice(&prim_states);
        b.extend_from_slice(&lod_controls);
        b
    };
    bin_block(71, &shape_body)
}

fn binary_shape_file(compressed: bool) -> Vec<u8> {
    let root = binary_quad_shape();
    let mut subheader = Vec::from(*b"JINX0T1b______\0\0");
    subheader.extend_from_slice(&root);
    if compressed {
        compressed_simisa(&subheader)
    } else {
        let mut out = Vec::from(*b"SIMISA@@@@@@@@@@");
        out.extend_from_slice(&subheader);
        out
    }
}

#[test]
fn binary_shape_with_matrix_and_material_loads() {
    for compressed in [false, true] {
        let bytes = binary_shape_file(compressed);
        let shape = parse_shape_bytes(&bytes, "binary_test.s").unwrap();
        assert_eq!(shape.triangle_count(), 2, "compressed {compressed}");
        assert_eq!(shape.positions.len(), 6);
        assert_eq!(shape.images, vec!["brick.ace".to_string()]);
        assert_eq!(shape.tri_material, vec![Some(0), Some(0)]);
        // The matrix moves the quad 10 m along X.
        assert!(
            (shape.positions[0][0] - 10.0).abs() < 1e-4,
            "{:?}",
            shape.positions[0]
        );
        assert!(
            (shape.positions[4][0] - 11.0).abs() < 1e-4,
            "{:?}",
            shape.positions[4]
        );
        assert!((shape.positions[0][1] - 0.0).abs() < 1e-4);
        assert_eq!(shape.normals[0], [0.0, 0.0, 1.0]);
        assert_eq!(shape.uvs[0], [0.0, 0.0]);
        assert_eq!(shape.uvs[1], [1.0, 0.0]);
        assert_eq!(shape.uvs[5], [0.0, 1.0]);
    }
    // Truncated binary data gives a reason, not a panic.
    let broken = binary_shape_file(false);
    assert!(parse_shape_bytes(&broken[..broken.len() / 2], "broken.s").is_err());
}

#[test]
fn text_shape_files_load_through_parse_shape_bytes() {
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/SampleLine");
    if sample.is_dir() {
        for (file, triangles) in [("sample.s", 12usize), ("sample_tree.s", 14usize)] {
            let bytes = std::fs::read(sample.join(file)).unwrap();
            let shape = parse_shape_bytes(&bytes, file).unwrap();
            assert_eq!(shape.triangle_count(), triangles, "{file}");
            assert_eq!(
                shape.images,
                vec![if file == "sample.s" {
                    "brick.ace".to_string()
                } else {
                    "foliage.ace".to_string()
                }]
            );
        }
        let loaded = load_shape(&sample, "sample.s").unwrap();
        assert_eq!(loaded.triangle_count(), 12);
    }
}

#[test]
fn shapes_and_textures_are_found_in_nested_folders() {
    let dir = std::env::temp_dir().join(format!("lts_shape_nested_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Some/Nested/Shapes")).unwrap();
    std::fs::create_dir_all(dir.join("Some/Textures")).unwrap();
    std::fs::write(
        dir.join("Some/Nested/Shapes/Weird.S"),
        binary_shape_file(true),
    )
    .unwrap();
    // Texture: 4x4 DXT1 raw ACE named Brick.ACE in a nested folder.
    let mut ace = ace_header(4, 4, 0x12, 0x10, &[]);
    ace.extend_from_slice(&[0u8; 4]);
    ace.extend_from_slice(&8u32.to_le_bytes());
    ace.extend_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0]);
    std::fs::write(dir.join("Some/Textures/Brick.ACE"), compressed_simisa(&ace)).unwrap();
    let found = find_shape(&dir, "weird.s").expect("nested shape");
    assert!(found.ends_with("Weird.S"));
    let shape = load_shape(&dir, "weird.s").unwrap();
    assert_eq!(shape.triangle_count(), 2);
    let (w, h, pixels) = load_route_texture(&dir, "brick.ace")
        .unwrap()
        .expect("texture");
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    // Missing texture: no file, no error, and one warning names the path and
    // the placeholder fallback.
    assert!(load_route_texture(&dir, "missing.ace").unwrap().is_none());
    let (pw, ph, pattern) = placeholder_texture("missing.ace");
    assert_eq!((pw, ph), (64, 64));
    assert_eq!(pattern.len(), 64 * 64 * 4);
    let lines = crate::content::lines();
    assert!(
        lines.iter().any(|line| {
            line.contains(&dir.join("missing.ace").display().to_string())
                && line.contains("placeholder pattern")
        }),
        "missing texture warning: {lines:?}"
    );
    // A missing shape gives a clear reason and a warning naming its path.
    assert!(
        load_shape(&dir, "nope.s")
            .unwrap_err()
            .contains("not found")
    );
    let lines = crate::content::lines();
    assert!(
        lines.iter().any(|line| {
            line.contains(&dir.join("nope.s").display().to_string())
                && line.contains("box or placeholder fallback")
        }),
        "missing shape warning: {lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shapes_can_have_more_than_one_material() {
    let text = "SIMISA@@@@@@JINX0T1t______\n\
shape ( \"Two\"\n\
  points ( 4 0 0 0  2 0 0  2 1 0  0 1 0 )\n\
  image_names ( 2 \"brick.ace\" \"roof.dds\" )\n\
  primitives ( 2\n\
    indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 2 ) tex_idxs ( 1 0 ) )\n\
    indexed_trilist ( 0 0 vertex_idxs ( 3 0 2 3 ) tex_idxs ( 1 1 ) )\n\
  )\n\
)\n";
    let shape = parse_shape(text, "two.s").unwrap();
    assert_eq!(shape.images.len(), 2);
    assert_eq!(shape.tri_material, vec![Some(0), Some(1)]);
    let groups = material_groups(&shape);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0], (0, vec![0, 1, 2]));
    assert_eq!(groups[1], (1, vec![0, 2, 3]));
    // tex_idxs points at textures, and iImage points at image_names.
    let mapped = "shape ( points ( 3 0 0 0 1 0 0 0 1 0 ) image_names ( 2 \"a.ace\" \"b.ace\" ) textures ( 2 texture ( iImage 1 ) texture ( iImage 0 ) ) primitives ( 1 indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 2 ) tex_idxs ( 1 0 ) ) ) )";
    let shape = parse_shape(mapped, "mapped.s").unwrap();
    assert_eq!(shape.tri_material, vec![Some(1)]);
}

#[test]
fn texture_search_prefers_local_dds_over_broken_ace_and_sibling_trains() {
    let base = std::env::temp_dir().join(format!(
        "lts_texfind_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let train_a = base.join("trainset/TrainA");
    let train_b = base.join("trainset/TrainB");
    std::fs::create_dir_all(&train_a).unwrap();
    std::fs::create_dir_all(&train_b).unwrap();
    // A valid 4x4 DXT1 DDS in this train's own folder.
    let mut dds = vec![0u8; 128];
    dds[0..4].copy_from_slice(b"DDS ");
    dds[12..16].copy_from_slice(&4u32.to_le_bytes());
    dds[16..20].copy_from_slice(&4u32.to_le_bytes());
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    std::fs::write(train_a.join("WheelFace.dds"), &dds).unwrap();
    // A broken ACE of the same stem in this train's folder and in a sibling.
    std::fs::write(train_a.join("WheelFace.ace"), b"not an ace").unwrap();
    std::fs::write(train_b.join("WheelFace.ace"), b"not an ace").unwrap();
    let roots = vec![train_a.clone(), base.join("trainset"), base.clone()];
    let (w, h, pixels) = load_route_texture_in(&roots, "WheelFace.ace")
        .unwrap()
        .expect("local DDS should be used when the ACE cannot be decoded");
    assert_eq!((w, h), (4, 4));
    assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ace_header_channel_entries_are_two_64_bit_values() {
    // A 1x1 RGB structured ACE. The channel table has 16 bytes per channel,
    // exactly as real MSTS/OpenRails ACE files store it.
    let mut body = ace_header(1, 1, 0, 0, &[(8, 3), (8, 4), (8, 5)]);
    assert_eq!(body.len(), 152 + 3 * 16);
    body.extend_from_slice(&[0u8; 4]); // one scanline offset
    body.extend_from_slice(&[200, 100, 50]); // R, G, B
    let (w, h, pixels) = parse_ace(&body).unwrap();
    assert_eq!((w, h), (1, 1));
    assert_eq!(pixels, vec![200, 100, 50, 255]);
}
