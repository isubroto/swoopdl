use std::collections::VecDeque;

pub(super) const HISTORY_SECONDS: f64 = 60.0;

#[derive(Default)]
pub(super) struct SpeedHistory {
    pub(super) samples: VecDeque<(f64, f64)>,
}

impl SpeedHistory {
    pub(super) fn observe(&mut self, now: f64, rate: Option<f64>) {
        while self
            .samples
            .front()
            .is_some_and(|&(at, _)| now - at > HISTORY_SECONDS)
        {
            self.samples.pop_front();
        }
        if let Some(rate) = rate.filter(|rate| rate.is_finite() && *rate >= 0.0) {
            if let Some(last) = self
                .samples
                .back_mut()
                .filter(|last| last.0.floor() == now.floor())
            {
                *last = (now, rate);
            } else {
                self.samples.push_back((now, rate));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SpeedHistory;

    #[test]
    fn speed_history_keeps_one_reading_per_second() {
        let mut history = SpeedHistory::default();
        history.observe(100.0, Some(5.0));
        history.observe(100.5, Some(8.0));
        history.observe(101.0, Some(10.0));

        assert_eq!(history.samples, [(100.5, 8.0), (101.0, 10.0)]);
    }

    #[test]
    fn speed_history_retains_exactly_the_last_minute_even_when_paused() {
        let mut history = SpeedHistory::default();
        history.observe(100.0, Some(5.0));
        history.observe(101.0, Some(10.0));
        history.observe(161.0, None);

        assert_eq!(history.samples, [(101.0, 10.0)]);

        history.observe(161.1, None);
        assert!(history.samples.is_empty());
    }

    #[test]
    fn speed_history_accepts_zero_but_ignores_invalid_readings() {
        let mut history = SpeedHistory::default();
        history.observe(100.0, Some(0.0));
        history.observe(101.0, Some(-1.0));
        history.observe(102.0, Some(f64::INFINITY));
        history.observe(103.0, Some(f64::NAN));

        assert_eq!(history.samples, [(100.0, 0.0)]);
    }
}
