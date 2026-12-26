//! Having what Veil draws with compiled before anyone waits for it. The graphics driver takes up
//! to some seconds the first time, after an install or an update of its own, and then keeps the
//! outcome on disk.

use std::thread;
use std::time::Duration;

use veil_platform::programs::{self, Run};

use crate::startup;

/// The command that does it. It is a process of its own because the memory a graphics driver takes
/// is only given back when the process ends.
pub const COMMAND: &str = "warm-up";

/// Have it done in the meantime.
pub fn start() {
    let work = || {
        if let Err(err) = in_another_process() {
            veil_platform::complain!("what it draws with is still to be compiled: {err}");
        }
    };
    // Without a thread to wait for it, the first capture has to do it.
    let _ = thread::Builder::new().spawn(work);
}

fn in_another_process() -> Result<(), String> {
    const LIMIT: Duration = Duration::from_secs(300);
    let veil = std::env::current_exe().map_err(|err| err.to_string())?;
    let compiling = Run::new(veil).arg(COMMAND).limit(LIMIT);
    compiling.output().map(drop).map_err(|err| err.to_string())
}

/// Do it here, behind everything else that wants the processor.
pub fn compile() -> Result<(), String> {
    programs::step_aside();
    startup::prepare();
    rune::warm_gpu_cache()
}
