//! The arithmetic of the dashboard's line charts (`chartScale.ts` in the TypeScript client):
//! round-number gridlines from zero, which steps the axis names, which step a pointer or a key
//! is at, and where a line breaks. `spec/chart_vectors.json` holds the two clients to the same
//! answers, so a chart's gridlines and labels fall where the other client draws them.

/// How many gridlines above zero a chart aims for; the round step chosen may give one or two
/// more or fewer.
pub const Y_TICKS: u32 = 4;

/// The room one date on the x-axis takes, so as many fit as the chart's width allows.
pub const X_LABEL_SPACE: f64 = 90.;

/// The values a chart's gridlines stand at, from zero to the top of its scale.
#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    /// The distance between two gridlines: 1, 2, or 5 times a power of ten, and at least one.
    pub step: f64,
    /// The value at the top of the plot: the first gridline at or above the largest value.
    pub ceiling: f64,
}

impl Scale {
    /// The scale of a chart whose largest value is `top` (negative values are drawn at zero).
    pub fn of(top: f64) -> Scale {
        let top = if top.is_finite() { top.max(0.) } else { 0. };
        let step = nice_step(top, f64::from(Y_TICKS));
        let ceiling = (step * (top / step).ceil()).max(step);
        Scale { step, ceiling }
    }

    /// The scale fitting every value of `series`, those missing left out.
    pub fn fitting<'a>(series: impl IntoIterator<Item = &'a [Option<f64>]>) -> Scale {
        let top = series
            .into_iter()
            .flat_map(|values| values.iter().flatten().copied())
            .fold(0., f64::max);
        Scale::of(top)
    }

    /// The values the gridlines stand at, from zero up to the ceiling.
    pub fn ticks(&self) -> Vec<f64> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let count = (self.ceiling / self.step).round() as u64;
        #[allow(clippy::cast_precision_loss)]
        (0..=count).map(|at| at as f64 * self.step).collect()
    }

    /// Where `value` stands between the plot's foot (0) and its top (1).
    pub fn height_of(&self, value: f64) -> f64 {
        value.max(0.) / self.ceiling
    }
}

/// A round step for ticks spanning `span`: 1, 2, or 5 times a power of ten, never below one.
pub fn nice_step(span: f64, ticks: f64) -> f64 {
    let rough = (span / ticks).max(1.);
    let magnitude = 10f64.powf(rough.log10().floor());
    let fraction = rough / magnitude;
    let nice = if fraction <= 1. {
        1.
    } else if fraction <= 2. {
        2.
    } else if fraction <= 5. {
        5.
    } else {
        10.
    };
    (nice * magnitude).max(1.)
}

/// The steps the x-axis names, of `count` steps across a plot `plot_width` wide: as many as fit
/// at [`X_LABEL_SPACE`] apart, at least the first and the last, spread evenly between them.
pub fn labelled_steps(count: usize, plot_width: f64) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit = (plot_width / X_LABEL_SPACE).floor().max(0.) as usize;
    let labels = fit.max(2).min(count);
    let mut steps: Vec<usize> = Vec::with_capacity(labels);
    for at in 0..labels {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let step = (at as f64 / (labels.max(2) - 1) as f64 * (count - 1) as f64).round() as usize;
        if steps.last() != Some(&step) {
            steps.push(step);
        }
    }
    steps
}

/// Where step `at` of `count` stands across a plot `plot_width` wide, from its start; a chart of
/// one step draws it at the end.
pub fn x_of(at: usize, count: usize, plot_width: f64) -> f64 {
    if count <= 1 {
        return plot_width;
    }
    #[allow(clippy::cast_precision_loss)]
    let share = at as f64 / (count - 1) as f64;
    share * plot_width
}

/// The step nearest a pointer `offset` across a plot `plot_width` wide, of `count` steps.
pub fn nearest_step(offset: f64, plot_width: f64, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    #[allow(clippy::cast_precision_loss)]
    let at = (offset / plot_width.max(1.) * last as f64).round();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some((at.max(0.) as usize).min(last))
}

/// A key a chart moves its crosshair with. Time runs left to right on a chart whichever way the
/// page is written, as charts of time conventionally do in right-to-left languages too, so the
/// arrows follow the picture rather than the reading direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKey {
    Left,
    Right,
    Home,
    End,
}

/// Where the crosshair goes from `current` (`None` while none is shown, which a move takes as
/// the latest step) on `key`, of `count` steps.
pub fn stepped(current: Option<usize>, key: ChartKey, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let from = current.unwrap_or(last).min(last);
    Some(match key {
        ChartKey::Home => 0,
        ChartKey::End => last,
        ChartKey::Left => from.saturating_sub(1),
        ChartKey::Right => (from + 1).min(last),
    })
}

/// The unbroken runs of a line: each the steps, in order, at which it has a value with one at
/// the step before. A step without a value breaks the line, and a value alone between two gaps
/// is a run of one, drawn as a dot.
pub fn runs(values: &[Option<f64>]) -> Vec<Vec<(usize, f64)>> {
    let mut runs: Vec<Vec<(usize, f64)>> = Vec::new();
    let mut joined = false;
    for (at, value) in values.iter().enumerate() {
        match value {
            Some(value) => {
                if joined && let Some(run) = runs.last_mut() {
                    run.push((at, *value));
                } else {
                    runs.push(vec![(at, *value)]);
                }
                joined = true;
            }
            None => joined = false,
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        scales: Vec<ScaleCase>,
        labelled_steps: Vec<LabelCase>,
        nearest_steps: Vec<NearestCase>,
        runs: Vec<RunCase>,
    }

    #[derive(Deserialize)]
    struct ScaleCase {
        top: f64,
        step: f64,
        ceiling: f64,
        ticks: Vec<f64>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LabelCase {
        count: usize,
        plot_width: f64,
        steps: Vec<usize>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct NearestCase {
        offset: f64,
        plot_width: f64,
        count: usize,
        step: Option<usize>,
    }

    #[derive(Deserialize)]
    struct RunCase {
        values: Vec<Option<f64>>,
        runs: Vec<Vec<(usize, f64)>>,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!("../../../../spec/chart_vectors.json")).unwrap()
    }

    #[test]
    fn scales_are_the_typescript_clients() {
        for case in vectors().scales {
            let scale = Scale::of(case.top);
            assert_eq!(scale.step, case.step, "the step for {}", case.top);
            assert_eq!(scale.ceiling, case.ceiling, "the ceiling for {}", case.top);
            assert_eq!(scale.ticks(), case.ticks, "the ticks for {}", case.top);
        }
    }

    #[test]
    fn the_axis_names_the_steps_the_typescript_client_does() {
        for case in vectors().labelled_steps {
            assert_eq!(
                labelled_steps(case.count, case.plot_width),
                case.steps,
                "{} steps across {}",
                case.count,
                case.plot_width
            );
        }
    }

    #[test]
    fn a_pointer_finds_the_step_the_typescript_client_does() {
        for case in vectors().nearest_steps {
            assert_eq!(
                nearest_step(case.offset, case.plot_width, case.count),
                case.step,
                "{} across {} of {} steps",
                case.offset,
                case.plot_width,
                case.count
            );
        }
    }

    #[test]
    fn lines_break_where_the_typescript_clients_do() {
        for case in vectors().runs {
            assert_eq!(runs(&case.values), case.runs, "{:?}", case.values);
        }
    }

    #[test]
    fn the_keys_move_the_crosshair_within_the_chart() {
        assert_eq!(stepped(None, ChartKey::Left, 5), Some(3));
        assert_eq!(stepped(None, ChartKey::Right, 5), Some(4));
        assert_eq!(stepped(Some(0), ChartKey::Left, 5), Some(0));
        assert_eq!(stepped(Some(2), ChartKey::Home, 5), Some(0));
        assert_eq!(stepped(Some(2), ChartKey::End, 5), Some(4));
        assert_eq!(stepped(Some(9), ChartKey::Left, 5), Some(3));
        assert_eq!(stepped(None, ChartKey::End, 0), None);
    }

    #[test]
    fn a_chart_of_one_step_draws_it_at_the_end() {
        assert_eq!(x_of(0, 1, 300.), 300.);
        assert_eq!(x_of(2, 5, 400.), 200.);
    }
}
