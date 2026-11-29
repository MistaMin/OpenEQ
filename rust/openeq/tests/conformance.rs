//! TS-1: the conformance kit on this plugin. Debug builds run Options::quick() (the Stop hook);
//! release builds run every rate and block size (the commit tester).

use openeq::OpenEQ;
use openplugin::testing::{Options, conformance};

openplugin::testing::install_allocator!();

#[test]
fn conforms() {
    let mut options = if cfg!(debug_assertions) { Options::quick() } else { Options::default() };
    // The JUCE build's latency follows its parameters: processing mode, linear-phase quality,
    // lookahead, drive, the suppressor and the split all add delay.
    options.latency_depends_on_params = true;
    conformance(OpenEQ::default, options).assert_pass();
}
