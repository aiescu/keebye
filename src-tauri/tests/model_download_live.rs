//! Live check of the shipping downloader, including sizes and a repeat on populated directories.
//! Use a new, empty scratch path and keep it outside the app support directory.
use keebye_lib::model_fetch::{
    canary_december_manifest, canary_manifest, december_manifest, default_llm_manifest,
    default_manifest, default_manifest_fp32, download_model, verify_installed_files,
};
use std::path::PathBuf;

#[tokio::test]
#[ignore = "fetches the selected public models"]
async fn fetch_and_verify() {
    let dir = PathBuf::from(
        std::env::var_os("KEEBYE_FRESH_DIR").expect("set KEEBYE_FRESH_DIR to a new directory"),
    );
    std::fs::create_dir(&dir).expect("KEEBYE_FRESH_DIR must not exist");
    for key in std::env::var("KEEBYE_CHECK_MODELS")
        .unwrap_or_else(|_| "parakeet".into())
        .split(',')
    {
        let bundle = match key {
            "parakeet" => default_manifest(),
            "december" => december_manifest(),
            "canary" => canary_manifest(),
            "canary_202612" => canary_december_manifest(),
            "fp32" => default_manifest_fp32(),
            "qwen" => default_llm_manifest(),
            _ => panic!("Unknown model {key}"),
        };
        let dest = dir.join(key);
        for pass in 0..2 {
            let time = std::time::Instant::now();
            let cap = bundle.files.iter().map(|f| f.size).sum::<u64>();
            let last = std::sync::Mutex::new((0, 0));
            let result = download_model(&bundle, &dest, |pct, current, total| {
                assert_eq!(total, cap);
                *last.lock().unwrap() = (pct, current);
            })
            .await;
            if let Err(e) = result {
                panic!("Model {key}, pass {pass} failed: {e}");
            }
            assert_eq!(last.into_inner().unwrap(), (100, cap));
            for f in &bundle.files {
                assert_eq!(
                    std::fs::metadata(dest.join(&f.rel_path)).unwrap().len(),
                    f.size
                );
            }
            println!(
                "verified {key} pass={pass} files={} bytes={cap} seconds={:.2}",
                bundle.files.len(),
                time.elapsed().as_secs_f32()
            );
        }
        // Exercise the same read-only verification as the Speech panel.
        assert!(verify_installed_files(&dest, &bundle).unwrap(), "{key}");
        println!("offline check passed for {key}");
    }
}
