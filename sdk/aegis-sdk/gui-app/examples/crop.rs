fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (src, dst) = (&args[1], &args[2]);
    let img = image::open(src).expect("open png");
    let crop = img.crop_imm(0, 0, 520, 320).resize(1040, 640, image::imageops::FilterType::Nearest);
    crop.save(dst).expect("save png");
    println!("crop written");
}
