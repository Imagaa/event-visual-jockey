use evj_media::image::load_image;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn loads_png_as_bgra() {
    let (w, h, px) = load_image(&fixture("red_64x36.png"), 4096).unwrap();
    assert_eq!((w, h), (64, 36));
    assert_eq!(px.len(), 64 * 36 * 4);
    // BGRA red (ffmpeg writes 253 after its YUV round trip)
    assert!(px[0] < 5 && px[1] < 5 && px[2] > 250 && px[3] == 255, "{:?}", &px[..4]);
}

#[test]
fn loads_jpg() {
    let (w, h, px) = load_image(&fixture("blue_36x64.jpg"), 4096).unwrap();
    assert_eq!((w, h), (36, 64));
    assert!(px[0] > 200 && px[2] < 50, "{:?}", &px[..4]); // blue-ish
}

/// Inserts an EXIF APP1 segment with the given orientation right after the JPEG SOI marker.
fn with_orientation(jpg: &[u8], orientation: u8) -> Vec<u8> {
    let mut app1 = vec![0xFF, 0xE1, 0x00, 0x22];
    app1.extend_from_slice(b"Exif\0\0II\x2A\0\x08\0\0\0");
    app1.extend_from_slice(&[1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0, 0, 0, 0, 0]);
    let mut out = jpg[..2].to_vec();
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpg[2..]);
    out
}

#[test]
fn exif_rotation_is_applied() {
    let jpg = std::fs::read(fixture("blue_36x64.jpg")).unwrap();
    let p = std::env::temp_dir().join(format!("evj-rot-{}.jpg", std::process::id()));
    std::fs::write(&p, with_orientation(&jpg, 6)).unwrap();
    let (w, h, _) = load_image(&p, 4096).unwrap();
    assert_eq!((w, h), (64, 36), "orientation 6 = rotate 90°");
}

#[test]
fn huge_images_are_downscaled() {
    let (w, h, px) = load_image(&fixture("red_64x36.png"), 32).unwrap();
    assert_eq!((w, h), (32, 18));
    assert_eq!(px.len(), 32 * 18 * 4);
}

#[test]
fn bad_images_are_errors() {
    assert!(load_image(&fixture("garbage.mov"), 4096).is_err());
    assert!(load_image(Path::new("C:/nope/x.png"), 4096).is_err());
}

/// Colour of a BGRA pixel by name: the quadrant test image is red | blue over lime | white.
fn colour(px: &[u8], w: u32, x: u32, y: u32) -> char {
    let i = ((y * w + x) * 4) as usize;
    let (b, g, r) = (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32);
    match (r > 180, g > 180, b > 180) {
        (true, false, false) => 'R',
        (false, false, true) => 'B',
        (false, true, false) => 'G',
        (true, true, true) => 'W',
        _ => panic!("({x},{y}) = BGR {b} {g} {r}: not one of the quadrant colours"),
    }
}

#[test]
fn all_eight_orientations() {
    // Stored picture (32×16): top-left red, top-right blue, bottom-left lime, bottom-right white.
    // What the viewer must see for each EXIF orientation (TIFF 6.0 / EXIF 2.3 table): corners
    // top-left, top-right, bottom-left, bottom-right.
    let want = [
        (1, "RBGW"), // as stored
        (2, "BRWG"), // mirrored left–right
        (3, "WGBR"), // rotated 180°
        (4, "GWRB"), // mirrored top–bottom
        (5, "RGBW"), // transposed (mirror + rotate 90° CW … about the main diagonal)
        (6, "GRWB"), // rotated 90° clockwise
        (7, "WBGR"), // transversed (about the other diagonal)
        (8, "BWRG"), // rotated 90° counter-clockwise
    ];
    let jpg = std::fs::read(fixture("quad_32x16.jpg")).unwrap();
    for (o, corners) in want {
        let p = std::env::temp_dir().join(format!("evj-orient-{}-{o}.jpg", std::process::id()));
        std::fs::write(&p, with_orientation(&jpg, o)).unwrap();
        let (w, h, px) = load_image(&p, 4096).unwrap();
        // Scaled down (long side 8): still turned.
        let (sw, sh, _) = load_image(&p, 8).unwrap();
        let _ = std::fs::remove_file(&p);
        let size = if o >= 5 { (16, 32) } else { (32, 16) };
        assert_eq!((w, h), size, "orientation {o}: size");
        let got: String = [(3, 3), (w - 4, 3), (3, h - 4), (w - 4, h - 4)].iter().map(|&(x, y)| colour(&px, w, x, y)).collect();
        assert_eq!(got, corners, "orientation {o}: corners TL TR BL BR");
        assert_eq!((sw, sh), (size.0 / 4, size.1 / 4), "orientation {o}: scaled size");
    }
}

fn assert_px(px: &[u8], want: [u8; 4], what: &str) {
    assert!(px.chunks(4).all(|p| p.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() <= 2)), "{what}: {:?}, want BGRA {want:?}", &px[..4]);
}

#[test]
fn sixteen_bit_and_grayscale_png() {
    // 16-bit RGBA: orange at half opacity (straight alpha, like WIC's 32bppBGRA).
    let (w, h, px) = load_image(&fixture("rgba16_8x4.png"), 4096).unwrap();
    assert_eq!((w, h, px.len()), (8, 4, 8 * 4 * 4));
    assert_px(&px, [0, 128, 255, 128], "16-bit RGBA");
    // 8-bit gray + alpha.
    let (_, _, px) = load_image(&fixture("graya_8x4.png"), 4096).unwrap();
    assert_px(&px, [128, 128, 128, 64], "gray + alpha");
    // 16-bit gray, opaque.
    let (_, _, px) = load_image(&fixture("gray16_8x4.png"), 4096).unwrap();
    assert_px(&px, [64, 64, 64, 255], "16-bit gray");
}

#[test]
fn cmyk_jpeg_is_an_error_or_rgb() {
    // Adobe CMYK JPEG (as Photoshop / print workflows write them), red.
    match load_image(&fixture("cmyk_16x8.jpg"), 4096) {
        Ok((w, h, px)) => {
            assert_eq!((w, h), (16, 8));
            assert!(px[2] > 180 && px[1] < 100 && px[0] < 100, "CMYK red came out as BGRA {:?}", &px[..4]);
        }
        Err(e) => eprintln!("CMYK JPEG refused cleanly: {e:#}"),
    }
}

#[test]
fn webp_loads() {
    let (w, h, px) = load_image(&fixture("green_8x4.webp"), 4096).unwrap();
    assert_eq!((w, h), (8, 4));
    assert_px(&px, [0, 255, 0, 255], "lossless WebP green");
}
