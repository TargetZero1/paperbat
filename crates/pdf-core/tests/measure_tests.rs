//! Calibrated engineering measurement tests (distance, perimeter, area).

use pdf_core::{
    MeasurementKind, MeasurementUnit, NormPoint, annotate_measurement, calibrate_scale,
    create_sample_pdf, measure_on_page, measure_points,
};
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_measure_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn unit_conversions_match_exact_pdf_points() {
    let p1 = NormPoint { x: 0.0, y: 0.0 };
    let p2 = NormPoint { x: 1.0, y: 0.0 };
    let inches = measure_points(
        1,
        72.0,
        72.0,
        MeasurementKind::Distance,
        &[p1, p2],
        MeasurementUnit::In,
        None,
    )
    .unwrap();
    let mm = measure_points(
        1,
        72.0,
        72.0,
        MeasurementKind::Distance,
        &[p1, p2],
        MeasurementUnit::Mm,
        None,
    )
    .unwrap();
    let cm = measure_points(
        1,
        72.0,
        72.0,
        MeasurementKind::Distance,
        &[p1, p2],
        MeasurementUnit::Cm,
        None,
    )
    .unwrap();

    assert!((inches.value - 1.0).abs() < 1e-6);
    assert!((mm.value - 25.4).abs() < 1e-4);
    assert!((cm.value - 2.54).abs() < 1e-5);
    assert_eq!(mm.formatted, "25.40 mm");
}

#[test]
fn calibrated_distance_perimeter_and_area_scale_correctly() {
    // 144 pt horizontal span represents 10 meters (2 in = 10 m => 1 in = 5 m)
    let page_w = 288.0;
    let page_h = 288.0;
    let cal = calibrate_scale(
        page_w,
        page_h,
        NormPoint { x: 0.0, y: 0.5 },
        NormPoint { x: 0.5, y: 0.5 },
        10.0,
        MeasurementUnit::M,
    )
    .unwrap();

    let rect = [
        NormPoint { x: 0.0, y: 0.0 },
        NormPoint { x: 0.5, y: 0.0 },  // 144 pt = 10 m
        NormPoint { x: 0.5, y: 0.25 }, // 72 pt = 5 m
        NormPoint { x: 0.0, y: 0.25 },
    ];
    let perim = measure_points(
        1,
        page_w,
        page_h,
        MeasurementKind::Perimeter,
        &rect,
        MeasurementUnit::Pt,
        Some(&cal),
    )
    .unwrap();
    let area = measure_points(
        1,
        page_w,
        page_h,
        MeasurementKind::Area,
        &rect,
        MeasurementUnit::Pt,
        Some(&cal),
    )
    .unwrap();

    assert!((perim.value - 30.0).abs() < 1e-4);
    assert_eq!(perim.formatted, "30.00 m");
    assert!((area.value - 50.0).abs() < 1e-4);
    assert_eq!(area.formatted, "50.00 m^2");
}

#[test]
fn measure_and_annotate_roundtrip_and_validation() {
    let dir = temp_dir("annotate");
    let src = dir.join("sample.pdf");
    let out = dir.join("annotated.pdf");
    create_sample_pdf(&src, 1).unwrap();

    let pts = [NormPoint { x: 0.1, y: 0.2 }, NormPoint { x: 0.6, y: 0.2 }];
    let m = measure_on_page(
        &src,
        1,
        MeasurementKind::Distance,
        &pts,
        MeasurementUnit::In,
        None,
    )
    .unwrap();
    assert!(m.value > 0.0);

    let drawn = annotate_measurement(
        &src,
        1,
        MeasurementKind::Distance,
        &pts,
        MeasurementUnit::In,
        None,
        &out,
    )
    .unwrap();
    assert!((drawn.value - m.value).abs() < 1e-6);
    assert!(out.is_file());
    assert!(std::fs::metadata(&out).unwrap().len() > std::fs::metadata(&src).unwrap().len());

    assert!(
        measure_on_page(
            &src,
            1,
            MeasurementKind::Area,
            &pts,
            MeasurementUnit::In,
            None
        )
        .is_err()
    );

    let _ = std::fs::remove_dir_all(dir);
}
