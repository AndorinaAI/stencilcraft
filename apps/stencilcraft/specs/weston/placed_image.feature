Feature: A placed image on the real canvas
  What a user does with a picture, with the pointer, on the real window: pick it, scale it from a
  corner handle, move it, undo. Run by `cargo xtask e2e` on a headless Weston (docs/adr/0004).

  @weston
  Scenario: Dragging a corner handle scales the picked image in proportion
    Given the app shows "apps/stencilcraft/specs/weston/placed-photo.stencilcraft"
    When I click inside the image
    Then the image is picked
    When I remember the image size
    And I drag the bottom-right handle by 30, 30
    Then the image is bigger than remembered
    And the image keeps its proportions

  @weston
  Scenario: Dragging the body of the picked image moves it without resizing
    Given the app shows "apps/stencilcraft/specs/weston/placed-photo.stencilcraft"
    When I click inside the image
    And I remember the image size
    And I remember where the image is
    And I drag the image by 20, 10
    Then the image has moved
    And the image has the size it had

  @weston
  Scenario: Undo puts a scaled image back
    Given the app shows "apps/stencilcraft/specs/weston/placed-photo.stencilcraft"
    When I click inside the image
    And I remember the image size
    And I drag the bottom-right handle by 30, 30
    Then the image is bigger than remembered
    When I press Ctrl+Z
    Then the image has the size it had

  @weston
  Scenario: Dragging the round knob above the picked image turns it
    Given the app shows "apps/stencilcraft/specs/weston/placed-photo.stencilcraft"
    When I click inside the image
    And I drag the rotate knob by 60, 0
    Then the image is turned
