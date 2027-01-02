use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_core::{CitationStyle, export_bibtex_library, extract_citation, find_supporting_quotes};
use std::path::PathBuf;

fn write_test_pdf(
    path: &std::path::Path,
    title: &str,
    author: &str,
    subject: &str,
    pages: &[&str],
) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let mut kids = Vec::new();
    for text in pages {
        let mut ops = vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 11.into()]),
            Operation::new("Td", vec![50.into(), 720.into()]),
        ];
        for line in text.lines() {
            ops.push(Operation::new("Tj", vec![Object::string_literal(line)]));
            ops.push(Operation::new("Td", vec![0.into(), (-16).into()]));
        }
        ops.push(Operation::new("ET", vec![]));

        let content = Content { operations: ops };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages.len() as i64,
        }),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    let mut info = Dictionary::new();
    if !title.is_empty() {
        info.set("Title", Object::string_literal(title));
    }
    if !author.is_empty() {
        info.set("Author", Object::string_literal(author));
    }
    if !subject.is_empty() {
        info.set("Subject", Object::string_literal(subject));
    }
    let info_id = doc.add_object(Object::Dictionary(info));
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);
    doc.save(path).unwrap();
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat-cit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn extract_citation_reads_metadata_doi_arxiv_and_formats_styles() {
    let dir = temp_dir("extract");
    let pdf = dir.join("paper.pdf");
    write_test_pdf(
        &pdf,
        "Fast {Offline} PDF Indexing",
        "Ada Lovelace; Grace Hopper",
        "doi: 10.1145/1234567.8901234",
        &["Fast Offline PDF Indexing\nPublished in 2024. arXiv:2405.12345v2\nSummary text."],
    );

    let cit = extract_citation(&pdf).unwrap();
    assert_eq!(cit.title, "Fast {Offline} PDF Indexing");
    assert_eq!(cit.authors, vec!["Ada Lovelace", "Grace Hopper"]);
    assert_eq!(cit.year, Some(2024));
    assert_eq!(cit.doi.as_deref(), Some("10.1145/1234567.8901234"));
    assert_eq!(cit.arxiv_id.as_deref(), Some("2405.12345v2"));
    assert!(cit.cite_key.starts_with("lovelace2024"));
    assert!(cit.bibtex.starts_with("@article{"));
    assert!(cit.bibtex.contains(r"\{Offline\}"));
    assert!(cit.bibtex.contains("archivePrefix = {arXiv},"));
    assert!(cit.apa.contains("https://doi.org/10.1145/1234567.8901234"));
    assert!(cit.ieee.contains("doi: 10.1145/1234567.8901234"));
    assert!(
        cit.markdown
            .contains("[DOI](https://doi.org/10.1145/1234567.8901234)")
    );
    assert_eq!(cit.format_style(CitationStyle::Apa), cit.apa);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_supporting_quotes_ranks_matching_page_first_and_skips_bad_files() {
    let dir = temp_dir("quotes");
    let a = dir.join("alpha.pdf");
    let b = dir.join("beta.pdf");
    let broken = dir.join("broken.pdf");

    write_test_pdf(
        &a,
        "Thermal Battery Study",
        "Elena Vance",
        "2023",
        &[
            "This study reviews urban architecture and glass facades.",
            "Lithium battery thermal runaway begins sharply above 150 degrees Celsius in sealed cells.",
        ],
    );
    write_test_pdf(
        &b,
        "Cooking Notes",
        "Bob Chef",
        "2022",
        &["Thermal cooking bags preserve moisture for slow roasting."],
    );
    std::fs::write(&broken, b"not a valid pdf").unwrap();

    let hits = find_supporting_quotes(
        &[b.clone(), broken, a.clone()],
        "battery thermal runaway above 150 degrees",
        5,
    )
    .unwrap();

    assert!(!hits.is_empty());
    assert_eq!(hits[0].file_name, "alpha.pdf");
    assert_eq!(hits[0].page_number, 2);
    assert!(hits[0].quote.to_lowercase().contains("thermal runaway"));
    assert_eq!(hits[0].inline_citation, "(Vance, 2023, p. 2)");

    let err = find_supporting_quotes(&[a], "   ", 5).unwrap_err();
    assert!(err.to_string().contains("empty"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_bibtex_library_deduplicates_colliding_cite_keys() {
    let dir = temp_dir("bibtex");
    let p1 = dir.join("one.pdf");
    let p2 = dir.join("two.pdf");
    let p3 = dir.join("three.pdf");

    for p in [&p1, &p2, &p3] {
        write_test_pdf(
            p,
            "Memory Safety",
            "Jane Doe",
            "",
            &["Memory Safety\nPublished 2025."],
        );
    }

    let bib = export_bibtex_library(&[p1, p2, p3]).unwrap();
    assert!(bib.contains("@misc{doe2025memory,"));
    assert!(bib.contains("@misc{doe2025memorya,"));
    assert!(bib.contains("@misc{doe2025memoryb,"));

    let _ = std::fs::remove_dir_all(&dir);
}
