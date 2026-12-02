//! Std-only two-axis dispatch for laser output (RED stub: bodies land in GREEN).

use std::fmt;

/// Writes one strategy's geometry for a block.
pub trait StrategyEmit<B, W> {
    /// Cover the block's geometry and write it to `sink`.
    fn emit(&self, block: &B, sink: &mut W) -> Result<(), DispatchError>;
}

/// Owns one tool: its dialect/power preparation and its supported strategies.
pub trait ToolDriver<T, S, B, W> {
    /// The tool id this driver serves.
    fn tool(&self) -> T;

    /// Write the machine dialect and power mode for one operation's block.
    fn prepare(&self, block: &B, sink: &mut W) -> Result<(), DispatchError>;

    /// The strategy body for `strategy`, if this tool supports it.
    fn strategy(&self, strategy: S) -> Option<&dyn StrategyEmit<B, W>>;
}

/// Why a (tool, strategy) pair produced no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// No tool was assigned to the operation.
    NoTool,
    /// No driver is registered for the tool.
    NoDriver(String),
    /// The driver does not support the strategy.
    Unsupported(String, String),
}

/// What [`Registry::run`] did with a (tool, strategy) pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The driver prepared and the strategy emitted.
    Emitted,
    /// Nothing was emitted, for the reported reason.
    Skipped(SkipReason),
}

/// Failure while registering or running a driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchError {
    /// A driver is already registered for the tool.
    DuplicateTool,
    /// A driver or strategy reported an error.
    Failed(String),
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateTool => {
                f.write_str("dispatch: a driver is already registered for this tool")
            }
            Self::Failed(message) => write!(f, "dispatch: {message}"),
        }
    }
}

impl std::error::Error for DispatchError {}

/// Drivers in registration order; deterministic, no hashing.
pub struct Registry<T, S, B, W> {
    drivers: Vec<Box<dyn ToolDriver<T, S, B, W>>>,
}

impl<T, S, B, W> Registry<T, S, B, W> {
    /// An empty registry.
    pub fn new() -> Self {
        Self {
            drivers: Vec::new(),
        }
    }
}

impl<T, S, B, W> Default for Registry<T, S, B, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, S, B, W> Registry<T, S, B, W>
where
    T: Copy + PartialEq + fmt::Debug,
    S: Copy + fmt::Debug,
{
    /// Add a driver.
    pub fn register<D>(&mut self, driver: D) -> Result<(), DispatchError>
    where
        D: ToolDriver<T, S, B, W> + 'static,
    {
        self.drivers.push(Box::new(driver));
        Ok(())
    }

    /// Run one (tool, strategy) pair.
    pub fn run(
        &self,
        _tool: Option<T>,
        _strategy: S,
        _block: &B,
        _sink: &mut W,
    ) -> Result<Outcome, DispatchError> {
        Ok(Outcome::Emitted)
    }
}
