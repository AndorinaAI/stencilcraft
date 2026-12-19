@OP-03
Feature: Operation profiles

  Scenario: the profiles panel lists the base profiles
    Given the profiles panel is open
    Then "Cut profile" is on screen
    And "Score profile" is on screen
    And "Engrave profile" is on screen
    And "Guide profile" is not on screen
    And "No operation profiles yet" is not on screen
    And "New profile" is on screen

  Scenario: creating a profile from a tool and strategy
    Given the profiles panel is open
    Then "Laser · Fill profile" is not on screen
    When I click "New profile"
    And I click "Laser · Fill profile"
    Then "Laser · Fill profile" is on screen

  @OP-03
  Scenario: a profile row links the selected operation to its defaults
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    Then operation 2 has kind "score"
    And operation 2 has colour "#f5a524"
    And the operations panel shows "Profile Score"

  @OP-03
  Scenario: a profile row unlinks and relinks the selected operation
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    Then the operations panel shows "Profile Score"
    When I click the link glyph "Unlink Profile Score"
    Then the operations panel shows "Profile none"
    When I click "Score profile"
    Then the operations panel shows "Profile Score"

  @OP-03
  Scenario: the cog edits a profile's parameters
    Given the profiles panel is open
    When I click "Profile settings Cut"
    Then "Power" is on screen
    And "Don't ask again" is on screen
    And "Apply to 1 linked operation(s)" is not on screen
    When I click "Cancel"
    Then "Power" is not on screen

  @OP-03
  Scenario: a Fill profile shows its own parameters and no kerf
    Given the profiles panel is open
    When I click "New profile"
    And I click "Laser · Fill profile"
    And I click "Profile settings Laser · Fill"
    Then "Line interval" is on screen
    And "Angle" is on screen
    And "Cross hatch" is on screen
    And "Kerf" is not on screen
    When I click "Cancel"

  @OP-03
  Scenario: extracting profiles adds an operation's settings
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I open the settings for operation 2
    And I set the power to 42
    And I click "Close"
    And I click "Extract profiles"
    Then "Cut 2 profile" is on screen

  @OP-03
  Scenario: the operation row's link glyph links the profile that runs its kind
    Given the operations and profiles panels are open
    And a placed image "photo.png"
    And a raster operation "photo" over image 1
    When I click "New profile"
    And I click "Laser · Raster profile"
    And I select operation 1
    And I click the dialog button "Close"
    Then the selected operations are 1
    # The unlinked operation's glyph names the profile that would take it.
    Then a label names "Link Profile Laser · Raster"
    When I click the link glyph "Link Profile Laser · Raster"
    Then "1 operation differs. Link anyway?" is on screen
    When I click the dialog button "Link anyway"
    # The status is set when every command applied; the row follows on repaint.
    Then "1 operation differs. Link anyway?" is not on screen
    And the status says "linked 1 operation(s) to Profile Laser · Raster"
    When I click "Profile settings Laser · Raster"
    Then a label names "Affects 1 linked operation."

  @OP-03
  Scenario: a profile row shows how many operations are linked to it
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 1
    And I click "Score profile"
    And I click "Link anyway"
    And I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    Then "2 linked to Profile Score" is on screen

  @OP-03
  Scenario: a profile row separates its description from the name button
    Given the profiles panel is open
    Then the profile row for "Score" shows a description

  @OP-03
  Scenario: a profile's colour well edits the profile colour
    Given the profiles panel is open
    When I click the colour well "Profile colour Cut"
    And I click the palette colour 5
    And I close the colour picker
    Then the profile "Cut" has colour "#ff0000"

  @OP-03
  Scenario: recolouring a profile recolours its linked operations
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    And I click the colour well "Profile colour Score"
    And I click the palette colour 9
    And I close the colour picker
    Then the profile "Score" has colour "#00ff00"
    And operation 2 has colour "#00ff00"

  @OP-03
  Scenario: applying a profile with different settings asks first
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I open the settings for operation 2
    And I set the power to 40
    And I click "Close"
    And I select operation 2
    And I click "Score profile"
    Then "1 operation differs. Link anyway?" is on screen
    When I click "Link anyway"
    Then operation 2 has kind "score"

  @OP-03
  Scenario: applying a profile asks how many shapes it changes
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    When I click "Profile settings Score"
    And I set the power to 50
    And I click "Apply"
    Then a label containing "This operation change will affect 3 shapes. Continue?" is on screen
    When I click "Cancel"
    Then operation 2 has kind "score"
    And a label containing "This operation change will affect" is not on screen

  @OP-03
  Scenario: Continue applies the profile after asking
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    When I click "Profile settings Score"
    And I set the power to 50
    And I click "Apply"
    Then a label containing "This operation change will affect 3 shapes. Continue?" is on screen
    When I click "Continue"
    Then operation 2 has power 50

  @OP-03
  Scenario: don't ask again applies the profile without asking
    Given the operations and profiles panels are open
    And a nested fixture with groups "outer" and "inner"
    And an operation "Cut 2" over shapes 1, 2, 3
    When I select operation 2
    And I click "Score profile"
    And I click "Link anyway"
    When I click "Profile settings Score"
    And I set the power to 50
    And I click "Don't ask again"
    And I click "Apply"
    Then a label containing "This operation change will affect" is not on screen
    And operation 2 has power 50
