//! Quick look: every slide of a deck as PNG (no animation packages).
//! `cargo run -p evj-pptx --example stills -- deck.pptx out_dir [width] [--no-system-fonts]`
use evj_pptx::{deck::Deck, media::Media, opc, render::Ctx, text::fonts, xml::Docs};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (input, out) = (std::path::PathBuf::from(&args[0]), std::path::PathBuf::from(&args[1]));
    let width: u32 = args.get(2).and_then(|w| w.parse().ok()).unwrap_or(1920);
    let system = !args.iter().any(|a| a == "--no-system-fonts");
    std::fs::create_dir_all(&out)?;
    let pkg = opc::Package::open(&input, opc::Limits::default())?;
    let docs = Docs::parse(&pkg);
    let deck = Deck::open(&pkg, &docs)?;
    let t = std::time::Instant::now();
    let mut fonts = fonts::FontStore::new(&fonts::FontOptions { dirs: fonts::default_font_dirs(), system });
    for ef in &deck.embedded_fonts {
        if let Ok(b) = pkg.bytes(&ef.part) {
            fonts.add_embedded(&ef.family, b);
        }
    }
    eprintln!("fonts: {} faces in {:?}", fonts.face_count(), t.elapsed());
    let media = Media::default();
    let height = (width as f64 * deck.size.1 / deck.size.0).round() as u32;
    for i in 0..deck.slides.len() {
        let t = std::time::Instant::now();
        let ctx = Ctx::new(&deck, i, &fonts, &media, width, height).unwrap();
        let pm = ctx.render().unwrap();
        evj_pptx::pngio::save(&pm, &out.join(format!("slide{:03}.png", i + 1)), true)?;
        eprintln!("slide {} in {:?}", i + 1, t.elapsed());
    }
    Ok(())
}
