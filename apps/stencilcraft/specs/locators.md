# Locators

Human phrase → accessible locator → source. Use this when translating a spoken
scenario into a step. Line numbers are from the worktree at the time of writing;
confirm with CodeGraph before relying on them.

| Human phrase (ES) | Locator (role + label) | Source |
| --- | --- | --- |
| "panel de geometría" | `Tree` labelled `Geometry` | `geometry_panel.rs` `geometry_panel` |
| "fila del grupo / de la forma" | `TreeItem` whose label starts with the name (`outer, 3 shapes`, `#2`) | `rows.rs` `push_shape_row` |
| "las etiquetas de operación de una forma" | `Button` `{name} operation on #{id}` (the accessible name starts with the painted operation name; contextual: opens that operation's actions) | `geometry_panel.rs` `geometry_panel` trailing cluster |
| "el desbordamiento de etiquetas" | `Button` `More operations for #{id}`; one `MenuItem` submenu per operation after the first three pills | `operation_popovers.rs` `tag_overflow_popup` |
| "quitar una forma de una operación" | menu item `Remove #{shape} from {operation}` | `operation_popovers.rs` `tag_overflow_popup` |
| "ocultar/mostrar una operación" | menu item `Hide|Show {operation}` (document visibility) | `operation_popovers.rs` `tag_overflow_popup` |
| "seleccionar los miembros de una operación" | menu item `Select members of {operation}` | `operation_popovers.rs` `tag_overflow_popup` |
| "panel de operaciones" | `Tree` labelled `Operations` | `operations_panel.rs` `operations_panel` |
| "fila de operación" | `TreeItem` `{name}, Pass {n} · {kind} · … · Profile {label|none}`; columns eye (enabled for Make), link toggle, label; trailing `Button` `Colour {name}` (craft-color well, no frame) | `operations_panel.rs` `operations_panel` |
| "visibilidad de una operación" | toggle `Button` `Visibility {label}` (column 0) | `operations_panel.rs` `operations_panel` |
| "enlazar/desenlazar un perfil" | toggle `Button` `Unlink Profile {name}` when linked / `Link Profile {name}` when detached (column 2); toggling edits the session detach marker | `operations_panel.rs` `operations_panel`, `craft_ui::list::ToggleColumn::new` |
| "fila miembro" | `TreeItem` `#{shape} · {operation}`; click/double-click selects the shape; drag onto an operation row moves it, Shift-drag copies it | `operations_panel.rs` `operations_panel` |
| "quitar un miembro" | `Button` `Remove #{shape} from {name}` (member row trailing) | `operations_panel.rs` `operations_panel` |
| "color de una operación" | trailing `Button` `Colour {name}`; popup `ListBox` `Palette` with cells `Palette colour 1`…`40` (`craft_color::SwatchTable`, ring inside the cell), plus `Hex`, `Clear colour`, `Close` | `operation_popovers.rs` `operation_color_popup`, `OPERATION_PALETTE` |
| "ajustes de una operación" | `Button` `Operation settings {name}`; popover `Kind`, `Power`, `Speed`, `Passes`, `Focus`, `Kerf` | `operation_popovers.rs` `operation_settings_popup` |
| "agrupar / desagrupar la selección" | `Button` `Group selection` / `Ungroup selected` | `geometry_panel.rs` `geometry_panel` footer |
| "confirmación de operación masiva" | dialog `Create {n} operations?`, `Button` `Continue` | `bulk.rs` `bulk_confirm_dialog` |
| "crear una operación por forma / para todas / " | `Button` `New operation from all selected`; menu `More new operation actions` → `New operation: each selected` / `all selected` | `operations_panel.rs` `operations_panel` footer, `bulk.rs` `request_bulk` |
| "seleccionar similares" | pill `Select similar` in the selection bar → menu `Same stroke` / `Same fill` / `Same stroke and fill`; then `New operation from all selected` | `bulk.rs` `select_similar` |
| "añadir la geometría seleccionada a la operación actual" | footer button `Add selected to current operation`; menu item `All selected to current operation`; drag a Geometry row onto an operation row | `operations_panel.rs` `operations_panel`, `geometry_panel.rs` `geometry_panel` |
| "parámetros de la estrategia en el perfil" | dialog `Profile: {name}` fields, by strategy: Fill `Line interval`, `Angle`, `Overscan`, `Flatten tolerance`, `Serpentine`, `Cross hatch`; Raster `Line interval`, `Overscan`, `Mode`, `Threshold`, `Min power`, `Max power`, `Invert`, `Scan angle`, `Serpentine`, `Dither`; no `Kerf` for Fill or Raster (shared `operation_popovers::strategy_parameters`) | `profile_popovers.rs` `profile_settings_popup` |
| "no volver a preguntar (aplicar perfil)" | footer checkbox `Don't ask again` in dialog `Apply profile?` / `Profile: {name}`; unticked Apply opens `Apply profile?` with `This operation change will affect {n} shape(s). Continue?` and `Continue` / `Cancel` | `profile_popovers.rs` `profile_settings_popup`, `profile_apply_confirm_dialog` |
| "perfiles" | panel `Profiles`: colour well button `Profile colour {name}` (opens a picker, writes `Profile.color`), button `{name} profile` (links; the accessible name starts with the painted profile name), separate description, counter `{n} linked to Profile {name}` / `No operations linked to Profile {name}`, cog `Profile settings {name}`; footer (right-aligned) `Extract profiles`, `Import profiles`, `Export profiles`. A differing selection opens `{n} operation(s) differ. Link anyway?` with `Cancel` / `Link anyway`. No `Profile Guide`, no `New profile` | `profiles_panel.rs` `profiles_panel` |
| "inspector" | `Header` `Shape #1 - Path` / `Document` | `main.rs` `inspector_panel` |
| "operación efectiva de la selección" | section `Operation`, values exposed as accesskit `value` (`Cut`, source name) | `main.rs` inspector |
| "menú Paneles" | `MenuItem` `Panels` → `Geometry`, `Operations`, `Profiles` | `menus.rs` |

## Notes

- `PropertyRow::word` draws a visible word but the accessible content is the
  row's `value`, so inspector assertions go through the header subtree and
  `value` (see `inspector_shows` in `specs.rs`).
- Rows and toggle cells need real pointer press/release frames; use
  `raw_click_label` / `raw_click_row_containing`, not `Node::click`. Double-click
  a member row with two press/release pairs in one frame batch.
- Overflow submenus are `MenuItem` rows (submenu rows keep `Role::MenuItem`); the
  `the menu item "…" is on screen` step checks that role.
- The menus live in `top_panel`; mount it with `boot_menu` to test reachability.
