//! Behaviour tests for the std-only two-axis dispatch.
//!
//! A tool driver decides the machine dialect and power mode (`prepare`); its
//! strategies decide how the geometry is covered (`emit`). Adding a strategy to
//! one tool must not change any other (tool, strategy) pair.

use stencilcraft_dispatch::{
    DispatchError, Outcome, Registry, SkipReason, StrategyEmit, ToolDriver,
};

type Sink = Vec<String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Laser,
    Creaser,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strategy {
    Line,
    Fill,
    Perforate,
    Score,
}

struct Block;

struct RecordingStrategy {
    id: Strategy,
    fail: bool,
}

impl StrategyEmit<Block, Sink> for RecordingStrategy {
    fn emit(&self, _block: &Block, sink: &mut Sink) -> Result<(), DispatchError> {
        if self.fail {
            return Err(DispatchError::Failed(format!("{:?} failed", self.id)));
        }
        sink.push(format!("emit:{:?}", self.id));
        Ok(())
    }
}

struct RecordingDriver {
    tool: Tool,
    strategies: Vec<(Strategy, RecordingStrategy)>,
}

impl RecordingDriver {
    fn new(tool: Tool, strategies: &[Strategy]) -> Self {
        Self {
            tool,
            strategies: strategies
                .iter()
                .map(|id| {
                    (
                        *id,
                        RecordingStrategy {
                            id: *id,
                            fail: false,
                        },
                    )
                })
                .collect(),
        }
    }

    fn failing(tool: Tool, id: Strategy) -> Self {
        Self {
            tool,
            strategies: vec![(id, RecordingStrategy { id, fail: true })],
        }
    }
}

impl ToolDriver<Tool, Strategy, Block, Sink> for RecordingDriver {
    fn tool(&self) -> Tool {
        self.tool
    }

    fn prepare(&self, _block: &Block, sink: &mut Sink) -> Result<(), DispatchError> {
        sink.push(format!("prepare:{:?}", self.tool));
        Ok(())
    }

    fn strategy(&self, strategy: Strategy) -> Option<&dyn StrategyEmit<Block, Sink>> {
        self.strategies
            .iter()
            .find(|(id, _)| *id == strategy)
            .map(|(_, emit)| emit as &dyn StrategyEmit<Block, Sink>)
    }
}

type TestRegistry = Registry<Tool, Strategy, Block, Sink>;

fn registry(strategies: &[Strategy]) -> Result<TestRegistry, DispatchError> {
    let mut registry = TestRegistry::new();
    registry.register(RecordingDriver::new(Tool::Laser, strategies))?;
    Ok(registry)
}

#[test]
fn prepare_then_emit_in_order_and_report_emitted() -> Result<(), DispatchError> {
    let registry = registry(&[Strategy::Line, Strategy::Fill])?;
    let mut sink = Sink::new();

    let outcome = registry.run(Some(Tool::Laser), Strategy::Line, &Block, &mut sink)?;

    assert_eq!(outcome, Outcome::Emitted);
    assert_eq!(sink, ["prepare:Laser", "emit:Line"]);
    Ok(())
}

#[test]
fn tool_without_a_driver_is_skipped_and_nothing_is_prepared() -> Result<(), DispatchError> {
    let registry = registry(&[Strategy::Line, Strategy::Fill])?;
    let mut sink = Sink::new();

    let outcome = registry.run(Some(Tool::Creaser), Strategy::Score, &Block, &mut sink)?;

    assert_eq!(
        outcome,
        Outcome::Skipped(SkipReason::NoDriver(format!("{:?}", Tool::Creaser)))
    );
    assert!(sink.is_empty(), "no registered driver may be touched");
    Ok(())
}

#[test]
fn unsupported_strategy_is_skipped_and_prepare_is_not_called() -> Result<(), DispatchError> {
    let registry = registry(&[Strategy::Line, Strategy::Fill])?;
    let mut sink = Sink::new();

    let outcome = registry.run(Some(Tool::Laser), Strategy::Perforate, &Block, &mut sink)?;

    assert_eq!(
        outcome,
        Outcome::Skipped(SkipReason::Unsupported(
            format!("{:?}", Tool::Laser),
            format!("{:?}", Strategy::Perforate),
        ))
    );
    assert!(
        sink.is_empty(),
        "prepare must not run for an unsupported strategy"
    );
    Ok(())
}

#[test]
fn no_tool_is_skipped() -> Result<(), DispatchError> {
    let registry = registry(&[Strategy::Line])?;
    let mut sink = Sink::new();

    let outcome = registry.run(None, Strategy::Line, &Block, &mut sink)?;

    assert_eq!(outcome, Outcome::Skipped(SkipReason::NoTool));
    assert!(sink.is_empty());
    Ok(())
}

#[test]
fn adding_a_strategy_changes_no_other_pair() -> Result<(), DispatchError> {
    let before = registry(&[Strategy::Line, Strategy::Fill])?;
    let after = registry(&[Strategy::Line, Strategy::Fill, Strategy::Perforate])?;

    for strategy in [Strategy::Line, Strategy::Fill] {
        let mut before_sink = Sink::new();
        let mut after_sink = Sink::new();

        let before_outcome = before.run(Some(Tool::Laser), strategy, &Block, &mut before_sink)?;
        let after_outcome = after.run(Some(Tool::Laser), strategy, &Block, &mut after_sink)?;

        assert_eq!(before_outcome, after_outcome);
        assert_eq!(before_sink, after_sink);
    }
    Ok(())
}

#[test]
fn duplicate_tool_registration_is_an_error() -> Result<(), DispatchError> {
    let mut registry = registry(&[Strategy::Line])?;

    let second = registry.register(RecordingDriver::new(Tool::Laser, &[Strategy::Fill]));

    assert_eq!(second, Err(DispatchError::DuplicateTool));
    Ok(())
}

#[test]
fn strategy_error_propagates_without_finishing_the_sink() -> Result<(), DispatchError> {
    let mut registry = TestRegistry::new();
    registry.register(RecordingDriver::failing(Tool::Laser, Strategy::Line))?;
    let mut sink = Sink::new();

    let result = registry.run(Some(Tool::Laser), Strategy::Line, &Block, &mut sink);

    assert!(matches!(result, Err(DispatchError::Failed(_))));
    assert_eq!(sink, ["prepare:Laser"]);
    Ok(())
}

#[test]
fn supports_matches_run_without_emitting() -> Result<(), DispatchError> {
    let registry = registry(&[Strategy::Line, Strategy::Fill])?;

    assert_eq!(registry.supports(Some(Tool::Laser), Strategy::Line), Ok(()));
    assert_eq!(
        registry.supports(Some(Tool::Creaser), Strategy::Score),
        Err(SkipReason::NoDriver(format!("{:?}", Tool::Creaser)))
    );
    assert_eq!(
        registry.supports(Some(Tool::Laser), Strategy::Perforate),
        Err(SkipReason::Unsupported(
            format!("{:?}", Tool::Laser),
            format!("{:?}", Strategy::Perforate),
        ))
    );
    assert_eq!(
        registry.supports(None, Strategy::Line),
        Err(SkipReason::NoTool)
    );
    Ok(())
}
