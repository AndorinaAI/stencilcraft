use super::*;
use stencilcraft_geom::Point;

fn export(doc: &Document) -> Result<String, ImportError> {
    let bytes = write_document(doc, "dxf", 72.0)?;
    Ok(String::from_utf8(bytes).expect("ASCII DXF"))
}

fn parsed_entities(dxf: &str) -> Vec<craft_dxf::model::Entity> {
    let tags = craft_dxf::parse_ascii(dxf).unwrap();
    let drawing = craft_dxf::model::Document::read(&tags);
    drawing
        .entities
        .iter()
        .map(craft_dxf::model::Entity::read)
        .collect()
}

fn parsed_layers(dxf: &str) -> Vec<craft_dxf::model::Layer> {
    let tags = craft_dxf::parse_ascii(dxf).unwrap();
    craft_dxf::model::Document::read(&tags).layers()
}

fn tri() -> kurbo::BezPath {
    let mut p = kurbo::BezPath::new();
    p.move_to(Point::new(0.0, 0.0));
    p.line_to(Point::new(40.0, 0.0));
    p.line_to(Point::new(20.0, 30.0));
    p.close_path();
    p
}

#[test]
fn has_header_entities_and_eof() {
    let doc = Document::default();
    let dxf = export(&doc).unwrap();
    let tags = craft_dxf::parse_ascii(&dxf).unwrap();
    let drawing = craft_dxf::model::Document::read(&tags);
    assert!(drawing.sections > 0);
    assert_eq!(drawing.header.insunits(), 4);
    assert_eq!(tags.last().and_then(craft_dxf::Tag::str_ref), Some("EOF"));
}

#[test]
fn closed_shape_is_closed_polyline() {
    let mut doc = Document::default();
    doc.layers[0].name = "cut".to_string();
    doc.push_shape(0, tri()).unwrap();
    doc.operations.push(stencilcraft_doc::Operation {
        id: 1,
        name: "cut".to_string(),
        kind: stencilcraft_doc::OperationKind::Cut,
        settings: Default::default(),
        color: None,
        visible: true,
        locked: false,
        members: vec![1],
        icon: None,
    });
    let dxf = export(&doc).unwrap();
    let entity = parsed_entities(&dxf).remove(0);
    assert_eq!(entity.common.layer, "STENCILCRAFT-CUT");
    let craft_dxf::model::EntityKind::LwPolyline(polyline) = entity.kind else {
        panic!("expected LWPOLYLINE")
    };
    assert!(polyline.closed);
    assert_eq!(polyline.vertices.len(), 3);
}

#[test]
fn layers_carry_operation_colours() {
    let mut doc = Document::default();
    doc.layers[0].name = "cut".to_string();
    doc.layers.push(stencilcraft_doc::Layer::new("score"));
    doc.layers[1].visible = false;
    doc.operations.push(stencilcraft_doc::Operation {
        id: 1,
        name: "cut".to_string(),
        kind: stencilcraft_doc::OperationKind::Cut,
        settings: Default::default(),
        color: None,
        visible: true,
        locked: false,
        members: vec![],
        icon: None,
    });
    doc.operations.push(stencilcraft_doc::Operation {
        id: 2,
        name: "score".to_string(),
        kind: stencilcraft_doc::OperationKind::Engrave,
        settings: Default::default(),
        color: None,
        visible: false,
        locked: false,
        members: vec![],
        icon: None,
    });
    let dxf = export(&doc).unwrap();
    let layers = parsed_layers(&dxf);
    let cut = layers
        .iter()
        .find(|layer| layer.name == "STENCILCRAFT-CUT")
        .unwrap();
    let score = layers
        .iter()
        .find(|layer| layer.name == "STENCILCRAFT-SCORE")
        .unwrap();
    assert_eq!(cut.color, craft_dxf::model::Color::Index(1));
    assert!(cut.on);
    assert_eq!(score.color, craft_dxf::model::Color::Index(5));
    assert!(!score.on);
    assert_eq!(layer_color(Some(&stencilcraft_doc::OperationKind::Cut)), 1);
    assert_eq!(
        layer_color(Some(&stencilcraft_doc::OperationKind::Engrave)),
        5
    );
}

fn cut_op(
    id: u64,
    name: &str,
    kind: stencilcraft_doc::OperationKind,
    members: Vec<u64>,
) -> stencilcraft_doc::Operation {
    stencilcraft_doc::Operation {
        id,
        name: name.to_string(),
        kind,
        settings: Default::default(),
        color: None,
        visible: true,
        locked: false,
        members,
        icon: None,
    }
}

#[test]
fn engrave_layer_names_survive_sanitising() {
    let mut doc = Document::default();
    doc.layers
        .push(stencilcraft_doc::Layer::new("scoring pass"));
    doc.push_shape(1, tri()).unwrap();
    doc.operations.push(cut_op(
        2,
        "scoring pass",
        stencilcraft_doc::OperationKind::Engrave,
        vec![1],
    ));
    let dxf = export(&doc).unwrap();
    let entity = parsed_entities(&dxf).remove(0);
    assert_eq!(entity.common.layer, "STENCILCRAFT-SCORING-PASS");
    let craft_dxf::model::EntityKind::LwPolyline(polyline) = entity.kind else {
        panic!("expected LWPOLYLINE")
    };
    assert!(
        polyline.closed,
        "a closed engrave contour must keep its last side"
    );
}

#[test]
fn export_flips_y_about_the_board_bottom_for_asymmetric_art() {
    let mut doc = Document::default();
    doc.board.height_mm = 100.0;
    let mut path = kurbo::BezPath::new();
    path.move_to((10.0, 20.0));
    path.line_to((40.0, 20.0));
    path.line_to((10.0, 70.0));
    path.close_path();
    let shape_id = doc.push_shape(0, path).unwrap().id;
    doc.operations.push(cut_op(
        1,
        "cut",
        stencilcraft_doc::OperationKind::Cut,
        vec![shape_id],
    ));
    let dxf = export(&doc).unwrap();
    let entity = parsed_entities(&dxf).remove(0);
    let craft_dxf::model::EntityKind::LwPolyline(polyline) = entity.kind else {
        panic!("expected LWPOLYLINE")
    };
    let coords: Vec<_> = polyline
        .vertices
        .iter()
        .map(|vertex| (vertex.x, vertex.y))
        .collect();
    assert_eq!(coords, [(10.0, 80.0), (40.0, 80.0), (10.0, 30.0)]);
}

#[test]
fn rejects_coordinate_overflow_when_reflecting_y() {
    let mut doc = Document::default();
    doc.board.height_mm = f64::MAX;
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, -f64::MAX));
    path.line_to((1.0, 0.0));
    let shape_id = doc.push_shape(0, path).unwrap().id;
    doc.operations.push(cut_op(
        1,
        "cut",
        stencilcraft_doc::OperationKind::Cut,
        vec![shape_id],
    ));
    doc.validate().unwrap();
    let ImportError::Bad { message, .. } = export(&doc).unwrap_err();
    assert_eq!(
        message,
        craft_file_import::Error::InvalidGeometry.to_string()
    );
}

#[test]
fn inf_board_is_rejected() {
    let mut doc = Document::default();
    doc.board.width_mm = f64::INFINITY;
    let model_error = doc.validate().unwrap_err();
    let ImportError::Bad { message, .. } = export(&doc).unwrap_err();
    assert_eq!(message, model_error.to_string());
}

#[test]
fn open_contour_closes_for_cut_only() {
    for kind in [OperationKind::Cut, OperationKind::Engrave] {
        let mut doc = Document::default();
        let mut path = tri();
        path.pop();
        let id = doc.push_shape(0, path).unwrap().id;
        let cut = matches!(kind, OperationKind::Cut);
        doc.operations.push(cut_op(1, "pass", kind, vec![id]));
        let entity = parsed_entities(&export(&doc).unwrap()).remove(0);
        let craft_dxf::model::EntityKind::LwPolyline(polyline) = entity.kind else {
            panic!("expected LWPOLYLINE")
        };
        assert_eq!(polyline.closed, cut);
        assert_eq!(polyline.vertices.len(), 3);
    }
}
