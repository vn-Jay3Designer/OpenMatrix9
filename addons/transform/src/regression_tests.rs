// SPDX-License-Identifier: LGPL-2.1-or-later
//! Regression tests kept from the previous Transform add-on (same results, Rhino 5 flow).

    use super::*;
    use om9_addon_abi::session::{Selected, apply};

    fn sel() -> Vec<Selected> {
        vec![Selected {
            id: "a".into(),
            kind: "curve".into(),
            bbox: [[0.0, 0.0, 0.0], [2.0, 2.0, 0.0]],
            ..Default::default()
        }]
    }
    fn run(command: &str, selection: Vec<Selected>, inputs: Vec<Input>) -> Vec<Reply> {
        let mut state = Value::Null;
        let mut out = Vec::new();
        for input in std::iter::once(Input::Start).chain(inputs) {
            let hover = matches!(input, Input::Hover { .. });
            let e = Event {
                command: command.into(),
                input,
                state: state.clone(),
                plane: Plane::default(),
                selection: selection.clone(),
                pick: None,
                settings: Default::default(),
            };
            let r = Transforms::step(&e).unwrap();
            if !hover {
                state = r.state.clone();
            }
            out.push(r);
        }
        out
    }
    fn pt(x: f64, y: f64, z: f64) -> Input {
        Input::Point { point: [x, y, z] }
    }
    fn txt(t: &str) -> Input {
        Input::Text { text: t.into() }
    }
    fn close(a: Vec3, b: Vec3) -> bool {
        dist(a, b) < 1e-9
    }

    #[test]
    fn nothing_selected_asks_for_objects_first() {
        let r = run(MOVE, vec![], vec![Input::Enter]);
        assert_eq!(r[0].want, Want::Objects);
        assert!(r[0].prompt.contains("Select objects to move"));
        assert!(
            r[1].error.is_some() && !r[1].done,
            "Enter with nothing selected is refused"
        );
    }

    #[test]
    fn move_and_duplicate() {
        let r = run(
            MOVE,
            sel(),
            vec![
                pt(1.0, 1.0, 0.0),
                Input::Hover {
                    point: [3.0, 1.0, 0.0],
                },
                pt(4.0, 5.0, 0.0),
            ],
        );
        assert_eq!(r[0].prompt, "Point to move from");
        assert_eq!(
            r[2].preview_transforms.len(),
            1,
            "hover previews the moved selection"
        );
        let op = r[3].transform.as_ref().unwrap();
        assert!(!op.keep_original);
        assert!(close(apply(&op.matrices[0], [0.0; 3]), [3.0, 4.0, 0.0]));
        assert!(r[3].messages[0].contains("Moved 5 mm"));
        // Duplicate places copies until Enter.
        let r = run(
            COPY,
            sel(),
            vec![
                pt(0.0, 0.0, 0.0),
                pt(10.0, 0.0, 0.0),
                pt(20.0, 0.0, 0.0),
                Input::Enter,
            ],
        );
        let op = r[4].transform.as_ref().unwrap();
        assert!(op.keep_original);
        assert_eq!(op.matrices.len(), 2);
        let r = run(
            COPY,
            sel(),
            vec![Input::Option {
                name: "InPlace".into(),
                value: None,
            }],
        );
        assert_eq!(r[1].transform.as_ref().unwrap().matrices[0], s::IDENTITY);
    }

    #[test]
    fn rotate_by_angle_and_by_reference_points() {
        let r = run(ROTATE, sel(), vec![pt(0.0, 0.0, 0.0), txt("90")]);
        let m = r[2].transform.as_ref().unwrap().matrices[0];
        assert!(close(apply(&m, [1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]));
        let r = run(
            ROTATE,
            sel(),
            vec![
                Input::Option {
                    name: "Copy".into(),
                    value: None,
                },
                pt(0.0, 0.0, 0.0),
                pt(1.0, 0.0, 0.0),
                pt(-1.0, 0.0, 0.0),
                // Rhino: with Copy=Yes the command keeps asking for more copies until Enter.
                Input::Enter,
            ],
        );
        let op = r[5].transform.as_ref().unwrap();
        assert!(op.keep_original, "Copy=Yes keeps the original");
        assert!(close(
            apply(&op.matrices[0], [1.0, 0.0, 0.0]),
            [-1.0, 0.0, 0.0]
        ));
        // Rotate 3D about the world x axis.
        let r = run(
            ROTATE3D,
            sel(),
            vec![pt(0.0, 0.0, 0.0), pt(5.0, 0.0, 0.0), txt("90")],
        );
        let m = r[3].transform.as_ref().unwrap().matrices[0];
        assert!(close(apply(&m, [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]));
        let r = run(ROTATE3D, sel(), vec![pt(0.0, 0.0, 0.0), pt(0.0, 0.0, 0.0)]);
        assert!(r[2].error.is_some());
    }

    #[test]
    fn mirror_keeps_the_original_by_default() {
        let r = run(MIRROR, sel(), vec![pt(5.0, 0.0, 0.0), pt(5.0, 10.0, 0.0)]);
        let op = r[2].transform.as_ref().unwrap();
        assert!(op.keep_original);
        assert!(close(
            apply(&op.matrices[0], [1.0, 3.0, 0.0]),
            [9.0, 3.0, 0.0]
        ));
        let r = run(
            MIRROR,
            sel(),
            vec![Input::Option {
                name: "YAxis".into(),
                value: None,
            }],
        );
        assert!(close(
            apply(
                &r[1].transform.as_ref().unwrap().matrices[0],
                [2.0, 1.0, 0.0]
            ),
            [-2.0, 1.0, 0.0]
        ));
    }

    #[test]
    fn scale_3d_2d_1d() {
        let r = run(SCALE3D, sel(), vec![pt(0.0, 0.0, 0.0), txt("2")]);
        let m = r[2].transform.as_ref().unwrap().matrices[0];
        assert!(close(apply(&m, [1.0, 1.0, 1.0]), [2.0, 2.0, 2.0]));
        let r = run(
            SCALE2D,
            sel(),
            vec![pt(0.0, 0.0, 0.0), pt(1.0, 0.0, 0.0), pt(3.0, 0.0, 0.0)],
        );
        let m = r[3].transform.as_ref().unwrap().matrices[0];
        assert!(
            close(apply(&m, [1.0, 1.0, 1.0]), [3.0, 3.0, 1.0]),
            "2D keeps the CPlane normal"
        );
        let r = run(
            SCALE1D,
            sel(),
            vec![pt(0.0, 0.0, 0.0), pt(0.0, 2.0, 0.0), pt(0.0, 5.0, 0.0)],
        );
        let m = r[3].transform.as_ref().unwrap().matrices[0];
        assert!(
            close(apply(&m, [1.0, 2.0, 1.0]), [1.0, 5.0, 1.0]),
            "1D along the picked direction"
        );
        let r = run(SCALE3D, sel(), vec![pt(0.0, 0.0, 0.0), txt("0")]);
        assert!(r[2].error.is_some());
    }

    #[test]
    fn arrays() {
        // Polar: 6 items over 360° → 5 copies at 60° steps.
        let r = run(
            ARRAY_POLAR,
            sel(),
            vec![pt(0.0, 0.0, 0.0), txt("6"), Input::Enter],
        );
        let op = r[3].transform.as_ref().unwrap();
        assert_eq!(op.matrices.len(), 5);
        let p = apply(&op.matrices[0], [10.0, 0.0, 0.0]);
        assert!(close(p, [5.0, 3f64.sqrt() * 5.0, 0.0]));
        // Partial fill: 3 items over 90° → last copy on 90°.
        let r = run(
            ARRAY_POLAR,
            sel(),
            vec![pt(0.0, 0.0, 0.0), txt("3"), txt("90")],
        );
        let op = r[3].transform.as_ref().unwrap();
        assert!(close(
            apply(&op.matrices[1], [1.0, 0.0, 0.0]),
            [0.0, 1.0, 0.0]
        ));
        let r = run(ARRAY_POLAR, sel(), vec![pt(0.0, 0.0, 0.0), txt("1")]);
        assert!(r[2].error.is_some());
        // Linear: 4 items 2.5 mm apart.
        let r = run(
            ARRAY_LINEAR,
            sel(),
            vec![txt("4"), pt(0.0, 0.0, 0.0), pt(2.5, 0.0, 0.0)],
        );
        let op = r[3].transform.as_ref().unwrap();
        assert_eq!(op.matrices.len(), 3);
        assert!(close(apply(&op.matrices[2], [0.0; 3]), [7.5, 0.0, 0.0]));
        // Rectangular 3 × 2 × 1 with 5 / 4 mm spacing → 5 copies.
        let r = run(
            ARRAY,
            sel(),
            // Rhino asks no Z spacing when there is one item in Z.
            vec![txt("3"), txt("2"), txt("1"), txt("5"), txt("4")],
        );
        let op = r[5].transform.as_ref().unwrap();
        assert_eq!(op.matrices.len(), 5);
        assert!(
            op.matrices
                .iter()
                .any(|m| close(apply(m, [0.0; 3]), [10.0, 4.0, 0.0]))
        );
    }
