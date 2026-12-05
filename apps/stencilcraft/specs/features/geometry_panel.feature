@GEO-04
Feature: Geometry panel

  Scenario: nested groups appear in the geometry tree
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    Then the geometry panel shows "outer"
    And the geometry panel shows "inner"
    And the geometry panel shows "#1"
    And the geometry panel shows "Layer 0"
    And the document has 2 groups

  Scenario: clicking a shape row selects that shape
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    When I click the geometry row "#2"
    Then the selected shapes are 2

  Scenario: clicking a group row deep-selects every member
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    When I click the geometry row "inner, 2 shapes"
    Then the selected shapes are 1, 2

  @GEO-04
  Scenario: a placed image is a geometry row that selects the image
    Given a placed image "photo.png"
    And all groups are expanded
    Then the geometry panel shows "photo.png"
    When I click the geometry row "photo.png"
    Then the selected image is 1
    And no shapes are selected

  @GEO-04
  Scenario: the geometry image row feeds a raster operation
    Given a placed image "photo.png"
    And a raster operation "Photo" over image 1
    And all groups are expanded
    When I click the geometry row "photo.png"
    And I select operation 1
    And I click "Add selected to current operation"
    And I expand operation 1
    Then a label containing "photo.png · Photo" is on screen

  Scenario: selecting a shape elsewhere selects its geometry row
    Given a nested fixture with groups "outer" and "inner"
    When shape 2 is selected
    Then the geometry panel shows "#2"
    And the geometry selection is shape 2

  Scenario: the canvas selection survives the geometry panel redrawing
    Given a nested fixture with groups "outer" and "inner"
    When shape 3 is selected
    And shape 1 is selected
    Then the selected shapes are 1
    And the geometry selection is shape 1

  Scenario: ungrouping dissolves the selected group
    Given a nested fixture with groups "outer" and "inner"
    And group 2 is selected in the geometry panel
    When I click "Ungroup selected"
    Then the document has 1 group

  @LY-01
  Scenario: operation tags are contextual pills
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    When I click "cut operation on #1"
    Then "Remove #1 from cut" is on screen
    And "Operations of #1" is not on screen

  @LY-01
  Scenario: geometry offers no operation creation
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    Then "New operation from outer" is not on screen
    And "New operation from #1" is not on screen

  @LY-01
  Scenario: geometry rows show no operation ids
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    And an operation "Cut 2" over shapes 1
    Then the geometry panel does not show "#1 #2"

  @LY-01
  Scenario: the tag overflow opens per-operation submenus
    Given a nested fixture with groups "outer" and "inner"
    And all groups are expanded
    And an operation "Cut 2" over shapes 1
    And an operation "Cut 3" over shapes 1
    And an operation "Cut 4" over shapes 1
    When I click "More operations for #1"
    Then the menu item "Cut 4" is on screen
