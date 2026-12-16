//! File-menu actions beyond open/save: import of the other vector formats (DXF, PDF, AI/EPS),
//! export to PDF/PNG/JPEG, Save Selection As and Close Tab.

use crate::StencilApp;

/// A vector format File › Import reads (through `stencilcraft-import`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    Dxf,
    Pdf,
    AiEps,
}

impl ImportKind {
    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Dxf => ("DXF", &["dxf"]),
            Self::Pdf => ("PDF", &["pdf"]),
            Self::AiEps => ("Illustrator or EPS", &["ai", "eps", "ps"]),
        }
    }
}

/// A format File › Export writes: the artwork SVG with `stencilcraft_svg::export_artwork`, the
/// others with `stencilcraft_import::write_document`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    ArtworkSvg,
    Pdf,
    Png,
    Jpeg,
}

impl ExportKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "svg",
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    /// The suggested file name, without its extension.
    fn file_stem(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "artwork",
            _ => "export",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "Artwork SVG",
            Self::Pdf => "PDF",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
        }
    }
}

/// Raster exports render at this resolution.
pub const EXPORT_DPI: f64 = 300.0;

impl StencilApp {
    /// Keep both desktop image pickers in sync with the shared raster capability registry.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_image_dialog(&mut self) {
        let extensions: Vec<_> = stencilcraft_import::FORMAT_CAPABILITIES
            .iter()
            .filter(|capability| capability.raster)
            .flat_map(|capability| capability.extensions.iter().copied())
            .collect();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Raster images", &extensions)
            .pick_file()
        {
            self.import_image(path);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_vector_dialog(&mut self, kind: ImportKind) {
        let (name, extensions) = kind.filter();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(name, extensions)
            .pick_file()
        {
            self.import_svg(path);
        }
    }

    /// The document as `kind`'s bytes.
    pub fn export_bytes(&self, kind: ExportKind) -> Result<Vec<u8>, String> {
        if kind == ExportKind::ArtworkSvg {
            return stencilcraft_svg::export_artwork(&self.engine.doc)
                .map(String::into_bytes)
                .map_err(|e| e.to_string());
        }
        stencilcraft_import::write_document(&self.engine.doc, kind.extension(), EXPORT_DPI)
            .map_err(|e| e.to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_dialog(&mut self, kind: ExportKind) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(kind.label(), &[kind.extension()])
            .set_file_name(format!("{}.{}", kind.file_stem(), kind.extension()))
            .save_file()
        else {
            return;
        };
        self.status = match self
            .export_bytes(kind)
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
        {
            Ok(()) => format!("exported {} to {}", kind.label(), path.display()),
            Err(e) => format!("{} export failed: {e}", kind.label()),
        };
    }

    /// Save the current artwork as another file without changing the open tab, save point,
    /// history, recent documents or recovery state. An already-open document must be saved
    /// through its own tab instead.
    pub fn save_copy_to(&self, path: &str) -> Result<(), String> {
        if self.tab_with_path(path).is_some() {
            return Err("Choose a different file; this document is already open".to_owned());
        }
        stencilcraft_doc::save_to(&self.engine.doc, path).map_err(|e| e.to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_copy_dialog(&mut self) {
        let suggested_name = format!(
            "{} copy.{}",
            self.doc_title,
            stencilcraft_doc::FORMAT_EXTENSION
        );
        let Some(path) = rfd::FileDialog::new()
            .add_filter("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])
            .set_file_name(suggested_name)
            .save_file()
        else {
            return;
        };
        let Some(path) = path.to_str() else {
            self.status = "File name is not valid Unicode".to_owned();
            return;
        };
        self.status = match self.save_copy_to(path) {
            Ok(()) => format!("saved a copy to {path}"),
            Err(error) => error,
        };
    }

    /// A copy of the document holding only the selected shapes (groups and pages kept).
    pub fn selection_document(&self) -> Option<stencilcraft_doc::Document> {
        if self.selected_shapes.is_empty() {
            return None;
        }
        let mut doc = self.engine.doc.clone();
        doc.shapes
            .retain(|shape| self.selected_shapes.contains(&shape.id));
        for layer in &mut doc.layers {
            layer.members.retain(|id| self.selected_shapes.contains(id));
        }
        doc.images.clear();
        Some(doc)
    }

    /// File › Save Selection As: save just the selection as its own document; the open
    /// document and its file are unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_selection_dialog(&mut self) {
        let Some(doc) = self.selection_document() else {
            self.status = "select shapes to save".to_string();
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])
            .set_file_name(format!("selection.{}", stencilcraft_doc::FORMAT_EXTENSION))
            .save_file()
        else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        self.status = match stencilcraft_doc::save_to(&doc, &path) {
            Ok(()) => format!("saved the selection to {path}"),
            Err(e) => e.to_string(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::Command;

    #[test]
    fn save_copy_keeps_original_save_point_and_undo_history() {
        let dir = std::env::temp_dir().join(format!(
            "sc-save-copy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let original = dir
            .join("original.stencilcraft")
            .to_string_lossy()
            .into_owned();
        let copy = dir.join("copy.stencilcraft").to_string_lossy().into_owned();
        let mut app = StencilApp::new(None);
        let saved = app.engine.doc.clone();
        stencilcraft_doc::save_to(&saved, &original).unwrap();
        app.open_path = Some(original.clone());
        app.saved_document = saved.clone();
        let recents = app.recent_files.clone();
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        let edited = app.engine.doc.clone();
        assert!(app.is_modified() && app.engine.can_undo());
        app.save_copy_to(&copy).unwrap();
        assert_eq!(stencilcraft_doc::load_from(&copy).unwrap(), edited);
        assert_eq!(stencilcraft_doc::load_from(&original).unwrap(), saved);
        assert_eq!(app.open_path.as_deref(), Some(original.as_str()));
        assert_eq!(app.recent_files, recents);
        assert!(app.is_modified() && app.engine.can_undo());
        assert!(app.save_copy_to(&original).is_err());
        assert_eq!(stencilcraft_doc::load_from(&original).unwrap(), saved);
        assert!(app.engine.undo());
        assert!(!app.is_modified());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exports_and_selection_copy() {
        let mut app = StencilApp::new(None);
        for x in [10.0, 40.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            });
        }
        for kind in [ExportKind::Pdf, ExportKind::Png, ExportKind::Jpeg] {
            let bytes = app.export_bytes(kind).expect("exports");
            assert!(bytes.len() > 16, "{kind:?}");
        }
        assert!(
            app.export_bytes(ExportKind::Pdf)
                .expect("pdf")
                .starts_with(b"%PDF")
        );
        assert!(app.selection_document().is_none());
        let first = app.engine.doc.shapes().map(|s| s.id).next().expect("shape");
        app.set_selection([first]);
        let doc = app.selection_document().expect("selection");
        assert_eq!(doc.shapes().count(), 1);
        assert_eq!(
            app.engine.doc.shapes().count(),
            2,
            "the document is unchanged"
        );
    }
}
