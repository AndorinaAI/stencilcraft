Feature: Nesting packs the placed images from the Effects panel
  What a person does: pick everything on the page, open Object ▸ Replicate ▸ Nesting…, set the
  packer and press Apply, on the real window through the real panel (docs/adr/0004). The document
  is ours: two cut-outs with a transparent margin on a 100 × 150 mm page.
  Walking 08-UAT item 20 on the operator's file found that the Operations dock is shorter than the
  effect it holds, so the primary action sat one scroll below the fold: Apply could not be clicked
  where it was reported, and the images never moved.

  @weston
  Scenario: Apply stays on screen and packs the placed images
    Given the app shows "apps/stencilcraft/specs/weston/nesting-two-cutouts.stencilcraft"
    When I remember where the images are
    And I press Ctrl+A
    And I click the menuitem "Object"
    And I click the menuitem "Replicate"
    And I click "Nesting…"
    And I click "Apply"
    Then both images have moved
    When I press Ctrl+Z
    Then both images are back where they were
