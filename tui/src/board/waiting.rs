//! The agents that need the person (#3313), for the panel's `/waiting`: those of the board's top part, in its order and in
//! its own rows.
use super::*;

/// The list while it is open. As on the board no row moves then: an agent that was answered stays in its place, and one that
/// begins to need the person comes in as the last row.
pub(crate) struct Waiting {
    /// all agents, whose names and sessions tell those of the rows apart
    all: Vec<Pane>,
    rows: Vec<Pane>,
    /// the rows whose agent is gone, by their place
    gone: HashSet<usize>,
    known: Sessions,
    now: u64,
}

impl Waiting {
    /// The list as it opens at `now` in the panel of pane `own`.
    pub fn of(ps: Vec<Pane>, own: &str, now: u64) -> Waiting {
        let mut list = Waiting {
            all: vec![],
            rows: vec![],
            gone: HashSet::new(),
            known: Sessions::default(),
            now,
        };
        list.known.meet(&ps, true);
        list.read(ps, own, now);
        list
    }

    /// Takes in a later read.
    pub fn read(&mut self, mut ps: Vec<Pane>, own: &str, now: u64) {
        ps.iter_mut().for_each(|p| p.here = p.id == own);
        self.known.meet(&ps, false);
        for (i, was) in self.rows.iter_mut().enumerate() {
            if self.gone.contains(&i) {
                continue;
            }
            match ps.iter().find(|p| p.id == was.id && (p.claude == was.claude || same_talk(was, p))) {
                Some(p) => *was = p.clone(),
                None => {
                    self.gone.insert(i);
                    was.ended = true;
                }
            }
        }
        let ps = sorted(ps, |p| raised(p, now));
        let has = |p: &Pane| (self.rows.iter().enumerate()).any(|(i, o)| o.id == p.id && !self.gone.contains(&i));
        let new: Vec<Pane> = ps.iter().filter(|p| p.part == Part::Needs && !has(p)).cloned().collect();
        self.rows.extend(new);
        (self.all, self.now) = (ps, now);
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many need the person now, as the board counts them.
    pub fn count(&self) -> usize {
        self.all.iter().filter(|p| p.part == Part::Needs).count()
    }

    /// The agent of row `i`, or its name when it is gone.
    pub fn agent(&self, i: usize) -> Option<Result<&Pane, String>> {
        let p = self.rows.get(i)?;
        Some(if self.gone.contains(&i) { Err(p.called()) } else { Ok(p) })
    }

    /// The rows in `w` columns, `sel` the lit one.
    pub fn lines(&self, sel: usize, w: usize, th: &Theme) -> Vec<Line<'static>> {
        const LEAD: usize = 2;
        let w = w.saturating_sub(LEAD);
        let look = Look::new(&self.all, (LEAD, w), &self.known, account_w(&self.all), self.now, th);
        let look = if w < TEXT_FROM { look.brief(&self.rows) } else { look };
        let row = |(i, p)| agent_row(p, i == sel, self.gone.contains(&i), &look);
        self.rows.iter().enumerate().map(row).collect()
    }

    /// The rows that `room` shows, from `top` on, with `sel` in sight where it is given, and the lines over and under them that
    /// say what is beyond.
    pub fn view(&self, top: usize, sel: Option<usize>, room: usize, w: usize, th: &Theme) -> (Shown, [Option<Line<'static>>; 2]) {
        let rows: Vec<Row> = (0..self.rows.len()).map(Row::Agent).collect();
        let shown = match sel {
            Some(r) => Shown::with(&rows, top, r, room),
            None => Shown::from(&rows, top, room),
        };
        let beyond = |arrow: &str, gone: &[Row]| beyond(arrow, gone, &self.rows, &[], w, self.now, th);
        (shown, shown.lines(&rows, room, th, beyond))
    }
}

/// Whether `a` and `b`, two reads of one pane, are of one conversation. Where one of them does not know it, as for an agent
/// without cockpit's hooks, the claude and the pane's process tell.
pub(crate) fn same_talk(a: &Pane, b: &Pane) -> bool {
    if a.holds.is_empty() || b.holds.is_empty() {
        a.claude == b.claude && a.pid == b.pid
    } else {
        a.holds == b.holds
    }
}
