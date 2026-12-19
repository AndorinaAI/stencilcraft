@UI-02
Feature: Menus and panels

  Background:
    Given the menu bar is open

  Scenario: the Window menu offers the Geometry and Operations panels
    When I open the "Window" menu
    Then "Geometry" is on screen
    And "Operations" is on screen

  Scenario: the Window menu offers the Profiles panel
    When I open the "Window" menu
    Then "Profiles" is on screen

  @UI-05
  Scenario: the square-tool repro reaches the G-code preview from the Machine menu
    Given the menu bar is open
    And a 20 by 20 mm square on the board
    When I open the "Machine" menu
    And I choose "Dry Run (G-code)"
    Then the G-code preview is open
    And the dry run has a burn move
