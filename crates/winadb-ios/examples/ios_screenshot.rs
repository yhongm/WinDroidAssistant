use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let out_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("iphone_screenshot.png"));

    let devices = winadb_ios::discover_ios_devices().await;
    println!("Discovered {} iOS device(s):", devices.len());
    for d in &devices {
        println!(
            "  - serial={} model={:?} product={:?} transport={:?} state={:?}",
            d.serial.as_str(),
            d.model,
            d.product,
            d.device,
            d.state
        );
    }

    match winadb_ios::capture_ios_screenshot(None).await {
        Ok(png) => {
            if let Err(e) = std::fs::write(&out_path, &png) {
                eprintln!("Failed to write {}: {e}", out_path.display());
                std::process::exit(1);
            }
            println!(
                "Screenshot saved to {} ({} bytes)",
                out_path.display(),
                png.len()
            );
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            std::process::exit(1);
        }
    }
}
