use std::hint::black_box;
use std::path::PathBuf;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use ormancy_deck::diagnostics::{BrowserState, Track, build_directory_views, directory_stats};

fn tracks(count: usize) -> Vec<Track> {
    (0..count)
        .map(|index| {
            let relative_path = PathBuf::from(format!(
                "Genre{:02}/Artist{:04}/Album{:04}/track{index:06}.flac",
                index % 32,
                index % 2_000,
                index % 10_000,
            ));
            Track {
                absolute_path: PathBuf::from("/music").join(&relative_path),
                relative_path,
                artist: Some(format!("Artist {}", index % 2_000)),
                title: format!("Track {index}"),
                album: Some(format!("Album {}", index % 10_000)),
                album_artist: None,
                compilation: false,
                disc_number: Some(1),
                track_number: Some((index % 20) as u32 + 1),
                duration: None,
            }
        })
        .collect()
}

fn deep_tracks(count: usize, depth: usize) -> Vec<Track> {
    let prefix = (0..depth)
        .map(|level| format!("level{level:02}"))
        .collect::<PathBuf>();
    (0..count)
        .map(|index| {
            let relative_path = prefix.join(format!("track{index:06}.flac"));
            Track {
                absolute_path: PathBuf::from("/music").join(&relative_path),
                relative_path,
                artist: Some(format!("Artist {}", index % 2_000)),
                title: format!("Track {index}"),
                album: Some("Deep tree".into()),
                album_artist: None,
                compilation: false,
                disc_number: Some(1),
                track_number: Some((index % 20) as u32 + 1),
                duration: None,
            }
        })
        .collect()
}

fn report_stats(shape: &str, count: usize, catalog: &[Track]) {
    let views = build_directory_views(catalog);
    let stats = directory_stats(&views);
    eprintln!(
        "catalog stats shape={shape} tracks={count} directories={} references={} index_capacity_bytes={} max_depth={}",
        stats.directory_count,
        stats.track_reference_count,
        stats.track_reference_capacity_bytes,
        stats.max_depth,
    );
}

fn catalog_benchmarks(c: &mut Criterion) {
    let mut group = c.benchmark_group("catalog");
    for count in [10_000, 100_000] {
        let catalog = tracks(count);
        for (shape, input) in [
            ("balanced", catalog.clone()),
            ("deep32", deep_tracks(count, 32)),
        ] {
            let mut harness = ormancy_deck::diagnostics::SessionDiagnostics::new(input);
            group.bench_function(BenchmarkId::new(format!("render_{shape}"), count), |b| {
                b.iter(|| harness.render())
            });
            group.bench_function(BenchmarkId::new(format!("snapshot_{shape}"), count), |b| {
                b.iter(|| harness.snapshot())
            });
            group.bench_function(BenchmarkId::new(format!("restore_{shape}"), count), |b| {
                b.iter(|| harness.restore())
            });
        }
        report_stats("balanced", count, &catalog);
        group.bench_with_input(
            BenchmarkId::new("build_directory_views", count),
            &catalog,
            |b, tracks| b.iter(|| build_directory_views(black_box(tracks))),
        );
        group.bench_with_input(
            BenchmarkId::new("browser_new", count),
            &catalog,
            |b, tracks| b.iter(|| BrowserState::new(black_box(tracks.clone()))),
        );
        let mut browser = BrowserState::new(catalog);
        browser
            .set_filter("artist:Artist album:Album".into(), false)
            .unwrap();
        group.bench_function(BenchmarkId::new("filter_rebuild", count), |b| {
            b.iter(|| browser.rebuild_preserving_selection().unwrap())
        });

        let deep = deep_tracks(count, 32);
        report_stats("deep32", count, &deep);
        group.bench_with_input(
            BenchmarkId::new("build_directory_views_deep32", count),
            &deep,
            |b, tracks| b.iter(|| build_directory_views(black_box(tracks))),
        );
        group.bench_with_input(
            BenchmarkId::new("browser_new_deep32", count),
            &deep,
            |b, tracks| b.iter(|| BrowserState::new(black_box(tracks.clone()))),
        );
        let mut deep_browser = BrowserState::new(deep);
        deep_browser
            .set_filter("artist:Artist album:Deep".into(), false)
            .unwrap();
        group.bench_function(BenchmarkId::new("filter_rebuild_deep32", count), |b| {
            b.iter(|| deep_browser.rebuild_preserving_selection().unwrap())
        });
    }
    group.finish();
}

criterion_group!(benches, catalog_benchmarks);
criterion_main!(benches);
