// SPDX-License-Identifier: LGPL-2.1-or-later
use om9_app::session::{Controller, InvocationOrigin};
use om9_core::{
    budget::Limits,
    geometry::{Geometry, Mesh},
    model::{Document, Entity},
};

#[test]
fn studio_dispatch_requires_inputs_and_saves_real_pixels_without_editing_the_model() {
    let mut doc = Document::with_template_tolerance("Studio");
    let e = Entity::new(
        "stone",
        Geometry::Mesh(Mesh {
            vertices: vec![[0., 0., 0.], [2., 0., 0.], [0., 2., 0.], [0., 0., 2.]],
            faces: vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
            normals: vec![],
            colors: vec![],
            corner_uvs: vec![],
        }),
        None,
    );
    doc.entities.insert(e.id, e);
    let mut c = Controller::new(doc, Limits::default()).unwrap();
    let revision = c.document().revision;
    let dir = std::env::temp_dir().join(format!("om9-studio-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("four views.png");
    let second = dir.join("copy.png");
    assert!(c.submit("RenderSetSpotLighttoView").is_err());
    assert!(c.submit("RenderSaveRenderWindowAs").is_err());
    for id in [
        "BuilderRenderEditor",
        "RenderSetRenderer",
        "RenderCreateSpotlight",
        "RenderSetSpotLighttoView",
        "RenderCreatePointLight",
        "RenderCreateLinearLight",
        "RenderCreateRectangularLight",
        "RenderCreateDirectionalLight",
        "BuilderFourViewCapture",
    ] {
        let target = c.icon_target(id, None).unwrap();
        assert!(target.enabled && !target.addon, "{id}");
        c.dispatch(&target.command, InvocationOrigin::Menu).unwrap();
    }
    c.submit(&format!("BuilderFourViewCapture \"{}\"", path.display()))
        .unwrap();
    assert!(c.submit(&format!("Render {}", path.display())).is_err());
    c.submit(&format!("SaveRenderWindowAs {}", second.display()))
        .unwrap();
    let image = image::open(&path).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (800, 800));
    assert!(image.pixels().any(|p| p != image.get_pixel(0, 0)));
    assert_eq!(image, image::open(&second).unwrap().to_rgb8());
    assert_eq!(c.document().revision, revision);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn alpha_erase_preserves_the_input_and_removes_or_flattens_transparency() {
    let mut c = Controller::new(
        Document::with_template_tolerance("Alpha"),
        Limits::default(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("om9-alpha-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let input = dir.join("before.png");
    let output = dir.join("after.png");
    let flat = dir.join("flat.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([4, 5, 6, 0]))
        .save(&input)
        .unwrap();
    let id = c.icon_target("gvAlphaErase", None).unwrap();
    assert!(id.enabled);
    c.dispatch(&id.command, InvocationOrigin::Menu).unwrap();
    let cmd = |p: &std::path::Path| format!("gvAlphaErase {} | {}", input.display(), p.display());
    c.submit(&cmd(&output)).unwrap();
    assert!(c.submit(&cmd(&output)).is_err());
    c.submit(&(cmd(&flat) + " | 114499")).unwrap();
    assert_eq!(
        image::open(&output).unwrap().into_rgb8().get_pixel(0, 0).0,
        [4, 5, 6]
    );
    assert_eq!(
        image::open(&flat).unwrap().into_rgb8().get_pixel(0, 0).0,
        [17, 68, 153]
    );
    assert!(image::open(&input).unwrap().color().has_alpha());
    assert!(!image::open(&flat).unwrap().color().has_alpha());
    for file in [input, output, flat] {
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn many_pictures_and_films_come_from_named_settings() {
    let mut doc = Document::with_template_tolerance("Studio");
    let mesh = Mesh {
        vertices: vec![[0., 0., 0.], [2., 0., 0.], [0., 2., 0.], [0., 0., 2.]],
        faces: vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
        normals: vec![],
        colors: vec![],
        corner_uvs: vec![],
    };
    let e = Entity::new("metal", Geometry::Mesh(mesh), None);
    doc.entities.insert(e.id, e);
    let mut c = Controller::new(doc, Limits::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("om9-film-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let at = dir.display();
    for id in ["BuilderBatchRender", "BuilderAnimationBuilder", "MatrixMovieMaker"] {
        assert!(c.icon_target(id, None).unwrap().enabled, "{id}");
        c.dispatch(id, InvocationOrigin::Menu).unwrap();
        assert!(c.submit(&format!("{id} Folder={at} Colour=1")).is_err());
    }
    // Two metals in four views; nothing is written over.
    let batch = format!("BuilderBatchRender Folder={at} Name=My ring Size=64x80 Metals=White,Gold Views=All Quality=Draft");
    c.submit(&batch).unwrap();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 8);
    assert!(c.submit(&batch).is_err());
    let one = |metal: &str| image::open(dir.join(format!("My ring-{metal}-Perspective.png"))).unwrap().to_rgb8();
    assert_eq!(one("White").dimensions(), (64, 80));
    assert_ne!(one("White"), one("Gold"));
    // The turn as pictures and film, then a film of the pictures of the folder.
    c.submit(&format!("BuilderAnimationBuilder Folder={at} Name=Turn Size=64 Frames=12 FPS=12 Output=Both Quality=Draft")).unwrap();
    c.submit(&format!("MatrixMovieMaker Folder={at} Movie=all FPS=10 Order=Reverse FadeOut=0.5")).unwrap();
    for (name, frames) in [("Turn.avi", 12_usize), ("all.avi", 20)] {
        let film = std::fs::read(dir.join(name)).unwrap();
        let word = |at: usize| u32::from_le_bytes(film[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&film[..4], &film[8..12], word(4) + 8, word(48)), (&b"RIFF"[..], &b"AVI "[..], film.len(), frames));
        // The table at the end leads to every picture.
        let table = 224 - 4 + word(216);
        assert_eq!((&film[table..table + 4], word(table + 4)), (&b"idx1"[..], 16 * frames));
        for k in 0..frames {
            let start = 220 + word(table + 16 + 16 * k);
            assert_eq!(&film[start..start + 4], b"00dc");
            let size = image::load_from_memory(&film[start + 8..start + 8 + word(start + 4)]).unwrap().width();
            assert_eq!(size, 64);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
