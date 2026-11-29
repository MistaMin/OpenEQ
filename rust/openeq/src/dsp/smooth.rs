//! Linear value smoothing with the step semantics of the JUCE build's SmoothedValue<float>.

#[derive(Clone, Copy, Debug)]
pub struct Smoothed {
    current: f32,
    target: f32,
    step: f32,
    countdown: i32,
    steps_to_target: i32,
}

impl Default for Smoothed {
    fn default() -> Self {
        Self { current: 0.0, target: 0.0, step: 0.0, countdown: 0, steps_to_target: 0 }
    }
}

impl Smoothed {
    pub fn reset(&mut self, sample_rate: f64, ramp_seconds: f64) {
        self.steps_to_target = (ramp_seconds * sample_rate).floor().max(0.0) as i32;
        self.set_current_and_target(self.target);
    }
    pub fn set_current_and_target(&mut self, v: f32) {
        self.current = v;
        self.target = v;
        self.countdown = 0;
    }
    pub fn set_target(&mut self, v: f32) {
        if v == self.target {
            return;
        }
        if self.steps_to_target <= 0 {
            self.set_current_and_target(v);
            return;
        }
        self.target = v;
        self.countdown = self.steps_to_target;
        self.step = (self.target - self.current) / self.countdown as f32;
    }
    pub fn is_smoothing(&self) -> bool {
        self.countdown > 0
    }
    pub fn current(&self) -> f32 {
        self.current
    }
    pub fn target(&self) -> f32 {
        self.target
    }
    pub fn next(&mut self) -> f32 {
        if !self.is_smoothing() {
            return self.target;
        }
        self.countdown -= 1;
        if self.is_smoothing() {
            self.current += self.step;
        } else {
            self.current = self.target;
        }
        self.current
    }
    pub fn skip(&mut self, n: i32) -> f32 {
        if n >= self.countdown {
            self.set_current_and_target(self.target);
            return self.target;
        }
        self.current += self.step * n as f32;
        self.countdown -= n;
        self.current
    }
}
