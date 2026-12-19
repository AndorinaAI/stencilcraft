Feature: Menus on the real window
  Controls found by their accessible name and reached with the pointer, on the real window (docs/adr/0004).
  The same journeys `specs/features/menus_and_panels.feature` runs on one panel, here on the whole shell.

  @weston
  Scenario: the Window menu offers the Geometry and Operations panels
    Given the app shows "examples/starter.stencilcraft"
    When I click the menuitem "Window"
    Then the menuitem "Geometry" is on screen
    And the menuitem "Operations" is on screen

  @weston
  Scenario: a menu that was never opened offers none of its items
    Given the app shows "examples/starter.stencilcraft"
    Then the menuitem "Geometry" is not on screen
