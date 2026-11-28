use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

const PNG_SIZES: [u32; 8] = [16, 32, 48, 64, 128, 256, 512, 1024];
const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

fn main() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut args = std::env::args_os().skip(1);
    let out_dir = args.next().map(PathBuf::from).unwrap_or_else(|| repo_root.join("assets/icons"));
    let svg_path = args.next().map(PathBuf::from).unwrap_or_else(|| repo_root.join("assets/icon.svg"));

    let svg_bytes = fs::read(&svg_path).unwrap_or_else(|e| panic!("failed to read {}: {e}", svg_path.display()));
    let tree = resvg::usvg::Tree::from_data(&svg_bytes, &resvg::usvg::Options::default())
        .expect("failed to parse assets/icon.svg");

    fs::create_dir_all(&out_dir).unwrap_or_else(|e| panic!("failed to create {}: {e}", out_dir.display()));

    for size in PNG_SIZES {
        let png = render_png(&tree, size);
        let path = out_dir.join(format!("fastcsv-{size}.png"));
        fs::write(&path, &png).unwrap_or_else(|e| panic!("failed to write {}: {e}", path.display()));
        println!("wrote {} ({} bytes)", path.display(), png.len());
    }

    let ico_images: Vec<(u32, Vec<u8>)> = ICO_SIZES.iter().map(|&size| (size, render_png(&tree, size))).collect();
    let ico_path = out_dir.join("fastcsv.ico");
    write_ico(&ico_path, &ico_images).unwrap_or_else(|e| panic!("failed to write {}: {e}", ico_path.display()));
    let ico_len = fs::metadata(&ico_path).map(|m| m.len()).unwrap_or(0);
    println!("wrote {} ({ico_len} bytes)", ico_path.display());
}

fn render_png(tree: &resvg::usvg::Tree, size: u32) -> Vec<u8> {
    let svg_size = tree.size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).expect("failed to allocate icon pixmap");
    let scale = (size as f32 / svg_size.width()).min(size as f32 / svg_size.height());
    let tx = (size as f32 - svg_size.width() * scale) * 0.5;
    let ty = (size as f32 - svg_size.height() * scale) * 0.5;
    let transform = resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, tx, ty);
    resvg::render(tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().expect("failed to encode icon PNG")
}

fn write_ico(path: &Path, images: &[(u32, Vec<u8>)]) -> std::io::Result<()> {
    let mut w = BufWriter::new(File::create(path)?);
    // ICONDIR header: reserved = 0, type = 1 (icon), count = images.len()
    w.write_all(&0u16.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&(images.len() as u16).to_le_bytes())?;

    let mut offset = 6u32 + 16u32 * (images.len() as u32);
    for (size, png) in images {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        w.write_all(&[dim, dim, 0, 0])?; // width, height, color_count, reserved
        w.write_all(&1u16.to_le_bytes())?; // planes
        w.write_all(&32u16.to_le_bytes())?; // bit_count
        w.write_all(&(png.len() as u32).to_le_bytes())?; // bytes_in_res
        w.write_all(&offset.to_le_bytes())?; // image_offset
        offset += png.len() as u32;
    }

    for (_, png) in images {
        w.write_all(png)?;
    }
    w.flush()
}
