//! Std-only two-axis dispatch for laser output.
//!
//! A [`ToolDriver`] owns one tool: `prepare` writes the machine dialect and power
//! mode (on/off command, feed, passes, power scaling) for one operation's
//! resolved block, and `strategy` exposes the [`StrategyEmit`] bodies that tool
//! supports. `emit` then writes the strokes. The host owns the block and sink
//! types; this crate has no dependency and performs no I/O.
//!
//! Registering another strategy on a tool changes the outcome of no other
//! (tool, strategy) pair: drivers are held in registration order and lookup is a
//! linear scan (OUT-06). Phase 6 adds a Fill body or a Raster strategy by
//! giving the Laser tool one more strategy through [`ToolDriver::strategy`], without touching the others.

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

/// A driver and one of its strategy bodies, borrowed from the registry.
type Resolved<'a, T, S, B, W> = (&'a dyn ToolDriver<T, S, B, W>, &'a dyn StrategyEmit<B, W>);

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
    /// Add a driver; a second driver for the same tool is [`DispatchError::DuplicateTool`].
    pub fn register<D>(&mut self, driver: D) -> Result<(), DispatchError>
    where
        D: ToolDriver<T, S, B, W> + 'static,
    {
        if self
            .drivers
            .iter()
            .any(|existing| existing.tool() == driver.tool())
        {
            return Err(DispatchError::DuplicateTool);
        }
        self.drivers.push(Box::new(driver));
        Ok(())
    }

    /// The driver and strategy body for a pair, or why there is none.
    ///
    /// The lookup is shared by [`Registry::supports`] and [`Registry::run`], so a
    /// UI badge cannot disagree with what the exporter does.
    fn resolve(
        &self,
        tool: Option<T>,
        strategy: S,
    ) -> Result<Resolved<'_, T, S, B, W>, SkipReason> {
        let Some(tool) = tool else {
            return Err(SkipReason::NoTool);
        };
        let Some(driver) = self.drivers.iter().find(|driver| driver.tool() == tool) else {
            return Err(SkipReason::NoDriver(format!("{tool:?}")));
        };
        let Some(body) = driver.strategy(strategy) else {
            return Err(SkipReason::Unsupported(
                format!("{tool:?}"),
                format!("{strategy:?}"),
            ));
        };
        Ok((driver.as_ref(), body))
    }

    /// Whether a driver and a strategy exist for a pair, without emitting.
    ///
    /// Same lookup as [`Registry::run`]: a missing tool, missing driver or
    /// unsupported strategy is an explicit [`SkipReason`].
    pub fn supports(&self, tool: Option<T>, strategy: S) -> Result<(), SkipReason> {
        self.resolve(tool, strategy).map(|_| ())
    }

    /// Run one (tool, strategy) pair: prepare the tool, then emit the strategy.
    ///
    /// A missing tool, missing driver or unsupported strategy is an explicit
    /// [`Outcome::Skipped`]; nothing is emitted for it.
    pub fn run(
        &self,
        tool: Option<T>,
        strategy: S,
        block: &B,
        sink: &mut W,
    ) -> Result<Outcome, DispatchError> {
        let (driver, body) = match self.resolve(tool, strategy) {
            Ok(found) => found,
            Err(reason) => return Ok(Outcome::Skipped(reason)),
        };
        driver.prepare(block, sink)?;
        body.emit(block, sink)?;
        Ok(Outcome::Emitted)
    }
}
