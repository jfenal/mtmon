use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use ratatui::{
    Frame,
    buffer::Buffer,
    crossterm::event::{MouseButton, MouseEvent, MouseEventKind},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Sparkline},
};

use crate::metrics::{Snapshot, cpu, disk, net, nfs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Cpu,
    Mem,
    Mhz,
    Net,
    Nfs,
    Disk,
    Diskmap,
    DiskGroups,
    Filesystem,
    Proc,
    Kernel,
}

impl View {
    fn name(&self) -> &'static str {
        match self {
            View::Cpu => "CPU",
            View::Mem => "MEMORY",
            View::Mhz => "MHz",
            View::Net => "NETWORK",
            View::Nfs => "NFS",
            View::Disk => "DISKS",
            View::Diskmap => "DISK MAP",
            View::DiskGroups => "DISK GROUPS",
            View::Filesystem => "FILESYSTEMS",
            View::Proc => "PROCESSES",
            View::Kernel => "KERNEL",
        }
    }

    /// All views in cycling order (declaration order). Keep in sync with the
    /// enum: `next` panics on a variant missing here.
    pub const ALL: [View; 11] = [
        View::Cpu,
        View::Mem,
        View::Mhz,
        View::Net,
        View::Nfs,
        View::Disk,
        View::Diskmap,
        View::DiskGroups,
        View::Filesystem,
        View::Proc,
        View::Kernel,
    ];

    /// Case-insensitive lookup for `--view <name>`: panel names and common
    /// aliases, ignoring case, spaces, `-` and `_`. Returns `None` for
    /// anything unknown.
    pub fn from_name(name: &str) -> Option<View> {
        let n = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
        match n.as_str() {
            "cpu" => Some(View::Cpu),
            "mem" | "memory" => Some(View::Mem),
            "mhz" => Some(View::Mhz),
            "net" | "network" => Some(View::Net),
            "nfs" => Some(View::Nfs),
            "disk" | "disks" => Some(View::Disk),
            "diskmap" => Some(View::Diskmap),
            "diskgroups" | "groups" => Some(View::DiskGroups),
            "fs" | "filesystem" | "filesystems" => Some(View::Filesystem),
            "proc" | "process" | "processes" => Some(View::Proc),
            "kernel" => Some(View::Kernel),
            _ => None,
        }
    }

    /// The next view in [`View::ALL`], wrapping around to the first.
    pub fn next(self) -> View {
        let i = Self::ALL
            .iter()
            .position(|&v| v == self)
            .expect("View variant missing from ALL");
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// Fixed height the panel stack reserves for this view, in rows (title and
    /// borders included). A lone panel ignores this and takes the whole content
    /// area instead (issue #19).
    ///
    /// # Content-size audit (issue #20)
    ///
    /// Every panel was soloed on a 100x60 terminal and its intrinsic content
    /// size measured (reference host: 16 cores, 3 disks, 2 NICs, NFS inactive).
    /// Three content shapes drive the reservations:
    ///
    /// * **list** — draws one row per item (core, interface, disk, mount,
    ///   process) and truncates gracefully with a `+N more` marker when the
    ///   window is short, so the reservation is a compact default and the
    ///   content adapts: Cpu, Mhz, Net, Disk, Filesystem, Proc.
    /// * **fixed** — draws a bounded block of rows; the reservation matches the
    ///   content exactly so no blank rows appear: Mem, Diskmap.
    /// * **host-dependent** — content height varies with what the host reports;
    ///   the reservation is a middle ground and the panel is flagged for the
    ///   future auto-layout mode: Nfs, DiskGroups, Kernel.
    ///
    /// | panel    | rows | shape          | measured intrinsic (solo)              | widest |
    /// |----------|------|----------------|----------------------------------------|--------|
    /// | Cpu      |   12 | list           | 7-row head + core list (25 @ 16 cores) |     99 |
    /// | Mem      |   22 | fixed          | ~20 content rows + borders (exact)     |     99 |
    /// | Mhz      |    6 | list           | one row per core (18 @ 16 cores)       |     97 |
    /// | Net      |   21 | list           | per-NIC table, fills the window        |     81 |
    /// | Nfs      |    8 | host-dependent | 4 inactive / ~27 active (22 counters)  |     56 |
    /// | Disk     |   10 | list           | per-disk rows, fills the window        |     75 |
    /// | Diskmap  |    5 | fixed          | 5 (exact)                              |     78 |
    /// | DiskGrp  |    6 | host-dependent | 4 unconfigured / grows per group       |     52 |
    /// | Filesys  |    8 | list           | mount list (15 on this host)           |     99 |
    /// | Proc     |   10 | list           | process list, fills the window         |     98 |
    /// | Kernel   |   10 | host-dependent | no true intrinsic (see flag below)     |     28 |
    ///
    /// "widest" is content columns. Panels truncate long lines rather than
    /// wrap, so a single height works across terminal widths — no panel needs
    /// width-dependent rows.
    ///
    /// # Flags for auto-layout
    ///
    /// * **Nfs** and **DiskGroups** are much shorter than allocated on typical
    ///   hosts (NFS inactive -> 2 content rows in an 8-row box; no disk groups
    ///   -> 2 rows in a 6-row box). They render blank rows and are candidates
    ///   for shrinking or merging.
    /// * **Kernel** has no fixed intrinsic height: its stats body is `Min(0)`
    ///   (variable) above two `Length(3)` sparkline footers, so it leaves a
    ///   blank gap when given extra rows and clips its stats when short. A
    ///   fixed `Length(13)` stats body would give it a true ~19-row intrinsic
    ///   height; until then its 10-row reservation is a compromise.
    pub fn rows(&self) -> u16 {
        match self {
            View::Cpu => 12,
            View::Mem => 18,
            View::Mhz => 6,
            View::Net => 21,
            View::Nfs => 8,
            View::Disk => 10,
            View::Diskmap => 5,
            View::DiskGroups => 6,
            View::Filesystem => 8,
            View::Proc => 10,
            View::Kernel => 10,
        }
    }
}

/// Narrowest a single column may be squeezed to before the layout drops a
/// column (issue #21). Below this the panels' tables clip badly, so a terminal
/// too narrow to fit the requested columns renders fewer of them.
const MIN_COL_W: u16 = 60;

/// Most columns the panel stack can be split into (issue #21).
const MAX_COLUMNS: usize = 3;

/// One panel instance in the layout: the view it draws, the rows it
/// reserves, where the last layout pass put it, and where its content is
/// scrolled.
///
/// Issue #19 keeps every panel a fixed-size window: `height` is set once
/// (defaulting to the measured [`View::rows`]) and never recomputed from
/// content, so refreshes and resizes never reflow the stack — a panel that
/// no longer fits is clipped, and content taller than the panel scrolls
/// inside it (`scroll`) instead of growing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panel {
    /// The view this panel draws.
    pub view: View,
    /// Rows reserved for this panel in the stack, borders and title included.
    pub height: u16,
    /// Screen area the last layout pass gave this panel; zero height when
    /// it was clipped off the bottom of the stack.
    pub rect: Rect,
    /// First visible content row. Only scrollable panels use it; the draw
    /// clamps it against the content on every frame.
    pub scroll: usize,
    /// Which column of a multi-column layout this panel sits in (issue #21).
    /// Always 0 while the stack is single-column. The layout clamps it to the
    /// columns that actually fit, so a panel parked past the last rendered
    /// column stacks into that column instead of disappearing.
    pub column: usize,
}

impl Panel {
    /// A panel at its measured default height, scrolled to the top.
    pub fn new(view: View) -> Self {
        Self {
            view,
            height: view.rows(),
            rect: Rect::default(),
            scroll: 0,
            column: 0,
        }
    }
}

/// Smallest panel a mouse drag can leave on screen: the title row, one
/// content row, and the bottom border (issue #22).
const MIN_PANEL_H: u16 = 3;

/// An in-progress mouse drag on a panel boundary (issue #22). The drag
/// anchor is the pointer's start row and the two reserved heights at the
/// moment the button went down; every motion event re-derives both heights
/// from that anchor, so the pair always sums to the same total and the
/// resize cannot drift.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// Boundary being dragged: index `i`, between panels `i` and `i + 1`.
    boundary: usize,
    /// Pointer row when the button went down.
    start_row: u16,
    /// Reserved height of the panel above the boundary at drag start.
    start_top: u16,
    /// Reserved height of the panel below the boundary at drag start.
    start_bottom: u16,
}

/// An in-progress mouse drag that reorders the panel stack (issue #23). The
/// dragged panel is identified by its view — views are unique in the stack,
/// so the view survives the panel moving to a different index mid-drag.
/// `row` is the current pointer row and `preview` the insertion target
/// recomputed on every motion event.
#[derive(Clone, Copy, Debug)]
struct ReorderDrag {
    /// The view being dragged; unique in the stack, so it identifies the
    /// panel even after the stack is re-ordered under the pointer.
    view: View,
    /// Current pointer row.
    row: u16,
    /// Insertion target: index of the panel the pointer is over (other than
    /// the dragged one), or `None` when the pointer is over the dragged panel
    /// or outside the stack. Computed from the last layout pass, which stays
    /// valid because a reorder drag never re-flows the stack until release.
    preview: Option<usize>,
}

/// Sort mode of the process view, mirroring nmon's t-view sort keys.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcSort {
    /// nmon key 1: nice, then priority (highest priority first).
    Nice,
    /// nmon key 3: CPU usage; the default.
    #[default]
    Cpu,
    /// nmon key 4: resident memory.
    Mem,
    /// nmon key 5: disk I/O bytes.
    Io,
}

impl ProcSort {
    pub fn label(self) -> &'static str {
        match self {
            ProcSort::Nice => "nice",
            ProcSort::Cpu => "cpu",
            ProcSort::Mem => "memory",
            ProcSort::Io => "i/o",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ProcSort::Nice => ProcSort::Cpu,
            ProcSort::Cpu => ProcSort::Mem,
            ProcSort::Mem => ProcSort::Io,
            ProcSort::Io => ProcSort::Nice,
        }
    }
}

const HIST: usize = 180;

/// Time constants of the rolling averages behind nmon's `l` key, in seconds.
const LONG_TAU: [f64; 3] = [60.0, 300.0, 900.0];
const LONG_LABELS: [&str; 3] = ["1m", "5m", "15m"];

/// Rolling 1/5/15-minute CPU averages. Exponentially weighted so the window
/// is expressed in *time* rather than samples: the sampling interval can be
/// changed at runtime with `+`/`-` and the averages stay meaningful.
#[derive(Clone, Debug, Default)]
pub struct LongAvg {
    /// Whole-machine average, `[1m, 5m, 15m]`.
    pub total: [f64; 3],
    /// Per-core averages, same order.
    pub per_core: Vec<[f64; 3]>,
    primed: bool,
}

impl LongAvg {
    /// Fold one instantaneous sample in. The first sample (and any sample
    /// after a core-count change) seeds the averages instead of easing them
    /// up from zero, which would take a quarter of an hour.
    fn update(&mut self, dt: f64, total: f64, cores: &[f64]) {
        // The first snapshot after startup has no previous counters to diff
        // against, so everything reads zero. Ignore it rather than seeding
        // the averages at zero, which would pin them there for a quarter of
        // an hour. This has to be tested before the resize below: per_core
        // starts empty, so the very first sample always looks like a resize.
        let degenerate = total <= 0.0 && cores.iter().all(|c| *c <= 0.0);
        if !self.primed && degenerate {
            return;
        }
        let resized = self.per_core.len() != cores.len();
        if resized {
            self.per_core = vec![[0.0; 3]; cores.len()];
        }
        let seed = !self.primed || resized;
        self.primed = true;
        let step = |slot: &mut [f64; 3], v: f64| {
            for (a, tau) in slot.iter_mut().zip(LONG_TAU) {
                if seed {
                    *a = v;
                } else {
                    *a += (1.0 - (-dt / tau).exp()) * (v - *a);
                }
            }
        };
        step(&mut self.total, total);
        for (slot, c) in self.per_core.iter_mut().zip(cores) {
            step(slot, *c);
        }
    }

    fn fmt_total(&self) -> String {
        LONG_LABELS
            .iter()
            .zip(self.total)
            .map(|(l, v)| format!("{l} {:>5.1}", nz(v)))
            .collect::<Vec<_>>()
            .join("  ")
    }
}

/// High-water marks tracked since the last reset (nmon `0`), mirroring nmon's
/// `cpu_peak` / `disk_busy_peak[]` / `net_read_peak` / `net_write_peak` arrays.
///
/// nmon paints CPU and disk peaks as a `>` marker on the plot line. ratatui's
/// `Sparkline` is a built-in widget we cannot annotate, and mtmon's disk and
/// network panels are tables rather than plots, so the peaks are surfaced as
/// text columns and titles instead. Same information, no marker glyph.
#[derive(Clone, Debug, Default)]
pub struct Peaks {
    /// Busiest whole-machine CPU seen, in percent.
    pub cpu: f64,
    /// Busiest %busy per disk, keyed by device name.
    pub disk_busy: HashMap<String, f64>,
    /// Peak receive rate per interface, in bytes/s.
    pub net_rx: HashMap<String, f64>,
    /// Peak transmit rate per interface, in bytes/s.
    pub net_tx: HashMap<String, f64>,
}

impl Peaks {
    fn update(&mut self, s: &Snapshot) {
        self.cpu = self.cpu.max(s.cpu.total);
        for d in &s.disk {
            let e = self.disk_busy.entry(d.name.clone()).or_insert(0.0);
            *e = e.max(d.busy_pct);
        }
        for d in &s.net {
            let rx = self.net_rx.entry(d.name.clone()).or_insert(0.0);
            *rx = rx.max(d.rx_bps);
            let tx = self.net_tx.entry(d.name.clone()).or_insert(0.0);
            *tx = tx.max(d.tx_bps);
        }
    }

    pub fn reset(&mut self) {
        self.cpu = 0.0;
        self.disk_busy.clear();
        self.net_rx.clear();
        self.net_tx.clear();
    }
}

const DIM: Style = Style::new().fg(Color::DarkGray);
const LABEL: Style = Style::new().fg(Color::Cyan);

pub struct Ui {
    /// Enabled panels in display order, each a fixed-height window. Always
    /// at least one panel: toggling the last one off is a no-op. The view
    /// keys (`c m M n N d o G j p t k`) toggle panels; `--view` and the
    /// auto-cycle solo one panel at a time.
    pub panels: Vec<Panel>,
    /// How many columns the panel stack is split into (issue #21). 1 is the
    /// single-column nmon layout; 2/3 split the width into equal columns. The
    /// effective count is clamped by the panel count and the terminal width,
    /// so narrow terminals fall back to one column.
    pub columns: usize,
    /// Height of the content area in the last draw: the upper bound a mouse
    /// drag can resize a panel to (issue #22).
    content_h: u16,
    /// The panel boundary being dragged with the mouse, if any (issue #22).
    drag: Option<Drag>,
    /// The panel boundary under the mouse pointer, for the hover highlight
    /// (issue #22).
    hover: Option<usize>,
    /// The panel being reordered with the mouse, if any (issue #23).
    reorder: Option<ReorderDrag>,
    /// The selected panel, the target of the `[`/`]` keyboard reorder and of
    /// the selection highlight (issue #23). `None` until `Tab` selects one.
    /// Tracked by view so re-ordering the stack never invalidates it.
    active: Option<View>,
    pub sort_mode: ProcSort,
    /// Process view shows command lines (nmon `u` args-only mode).
    pub args_mode: bool,
    pub show_help: bool,
    pub help_scroll: u16,
    /// Pixel graphics mode: suppresses the text sparkline so the pixel
    /// graph rendered underneath shows through.
    pub graphics: bool,
    /// Cell region of the CPU history graph, for pixel overlay placement.
    pub graph_rect: Rect,
    /// Visible process rows from the last draw; page size for scrolling.
    pub proc_rows: usize,
    /// Visible help rows from the last draw; page size for help scrolling.
    pub help_rows: usize,
    /// Disk groups from `-g <file>`; empty for `-g auto` (derived at draw).
    pub disk_groups: Vec<disk::DiskGroup>,
    /// `-g auto`: derive one group per whole disk from the disk list.
    pub disk_groups_auto: bool,
    /// CPU view `C`: one thin bar per core, several cores per row.
    pub cpu_wide: bool,
    /// CPU view `l`: show the rolling 1/5/15-minute averages.
    pub long_avg: bool,
    /// `H`: show the rolling memory-usage history above the memory bars.
    pub mem_history: bool,
    /// `b`: monochrome. Colours are stripped from the finished buffer rather
    /// than threaded through every styled span, so bold and dim survive and
    /// the layout still reads. Also keeps 24-bit escape sequences off slow
    /// SSH links.
    pub bw: bool,
    /// `B`: drop the panel borders in favour of a rule under each title, the
    /// way nmon draws when its box option is off.
    pub no_box: bool,
    /// `.`: hide near-idle disks (%busy < 1) and processes (%CPU < 0.1), the
    /// same two thresholds nmon applies to its disk and process panels.
    pub busy_only: bool,
    /// High-water marks for the current run; `0` clears them.
    pub peaks: Peaks,
    long: LongAvg,
    interval: Arc<AtomicU64>,
    host: String,
    cap: Option<(String, u64, u64, bool)>,
    hist_cpu: VecDeque<u64>,
    hist_mem: VecDeque<u64>,
    hist_net_rx: VecDeque<u64>,
    hist_net_tx: VecDeque<u64>,
    hist_disk_r: VecDeque<u64>,
    hist_disk_w: VecDeque<u64>,
    hist_ctxt: VecDeque<u64>,
    hist_intr: VecDeque<u64>,
    hist_fork: VecDeque<u64>,
}

impl Ui {
    pub fn new(interval: Arc<AtomicU64>) -> Self {
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        Self {
            panels: vec![Panel::new(View::Cpu)],
            columns: 1,
            content_h: 0,
            drag: None,
            hover: None,
            reorder: None,
            active: None,
            sort_mode: ProcSort::default(),
            args_mode: false,
            show_help: false,
            help_scroll: 0,
            graphics: false,
            graph_rect: Rect::default(),
            proc_rows: 0,
            help_rows: 0,
            disk_groups: Vec::new(),
            disk_groups_auto: false,
            cpu_wide: false,
            long_avg: false,
            mem_history: true,
            bw: false,
            no_box: false,
            busy_only: false,
            peaks: Peaks::default(),
            long: LongAvg::default(),
            interval,
            host,
            cap: None,
            hist_cpu: VecDeque::new(),
            hist_mem: VecDeque::new(),
            hist_net_rx: VecDeque::new(),
            hist_net_tx: VecDeque::new(),
            hist_disk_r: VecDeque::new(),
            hist_disk_w: VecDeque::new(),
            hist_ctxt: VecDeque::new(),
            hist_intr: VecDeque::new(),
            hist_fork: VecDeque::new(),
        }
    }

    /// CPU history samples (percent, newest last) for the pixel graph.
    pub fn cpu_history(&self) -> Vec<u64> {
        self.hist_cpu.iter().copied().collect()
    }

    pub fn set_capture(&mut self, cap: Option<&crate::capture::Capture>) {
        self.cap = cap.map(|c| (c.path().to_string(), c.written(), c.total(), c.failed()));
    }

    /// Whether `view` is currently in the panel stack.
    pub fn has(&self, view: View) -> bool {
        self.panels.iter().any(|p| p.view == view)
    }

    /// The panel showing `view`, if it is in the stack.
    pub fn panel(&self, view: View) -> Option<&Panel> {
        self.panels.iter().find(|p| p.view == view)
    }

    /// Mutable access to the panel showing `view`.
    pub fn panel_mut(&mut self, view: View) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|p| p.view == view)
    }

    /// The views in the stack, in display order.
    pub fn views(&self) -> Vec<View> {
        self.panels.iter().map(|p| p.view).collect()
    }

    /// Show only `view`: used by `--view` and by the auto-cycle, which walks
    /// the panels one at a time for screenshots. A panel already in the stack
    /// keeps its reserved height and scroll; a new one starts at its
    /// measured default height.
    pub fn solo(&mut self, view: View) {
        let mut panel = match self.panels.iter().position(|p| p.view == view) {
            Some(i) => self.panels.remove(i),
            None => Panel::new(view),
        };
        // Soloed panels are the only panel, which fills the content area;
        // park it in column 0 so a later re-stack starts clean.
        panel.column = 0;
        self.panels = vec![panel];
    }

    /// nmon-style toggle: add `view` to the stack or remove it. The stack
    /// always keeps at least one panel, so toggling the only panel shown is
    /// a no-op rather than a blank screen.
    pub fn toggle_panel(&mut self, view: View) {
        if self.has(view) {
            if self.panels.len() > 1 {
                self.panels.retain(|p| p.view != view);
            }
        } else {
            self.panels.push(Panel::new(view));
        }
    }

    /// Scroll offset of the process panel's list.
    pub fn proc_scroll(&self) -> usize {
        self.panel(View::Proc).map(|p| p.scroll).unwrap_or(0)
    }

    /// Scroll the process panel's list. No-op when the panel is not in the
    /// stack; out-of-range values are clamped against the content on the
    /// next draw.
    pub fn set_proc_scroll(&mut self, scroll: usize) {
        if let Some(p) = self.panel_mut(View::Proc) {
            p.scroll = scroll;
        }
    }

    /// Clamp `view`'s scroll against its visible content: a resize, a
    /// re-sort, or a filtered list can leave the scroll past the end.
    fn clamp_scroll(&mut self, view: View, max: usize) {
        if let Some(p) = self.panel_mut(view) {
            p.scroll = p.scroll.min(max);
        }
    }

    /// Screen row of boundary `i` (issue #22): the top — title — row of the
    /// panel below it. None when either side of the boundary is clipped off
    /// the bottom of the stack.
    fn boundary_row(&self, i: usize) -> Option<u16> {
        let bottom = self.panels.get(i + 1)?;
        if self.panels.get(i)?.rect.height == 0 || bottom.rect.height == 0 {
            return None;
        }
        Some(bottom.rect.y)
    }

    /// Index of the panel boundary hit by screen row `row`: boundary `i`
    /// sits between panels `i` and `i + 1`. None for a lone stack, clipped
    /// panels, and the header and footer rows.
    pub fn boundary_at(&self, row: u16) -> Option<usize> {
        (0..self.panels.len().saturating_sub(1)).find(|&i| self.boundary_row(i) == Some(row))
    }

    /// Handle one mouse event (issues #22 and #23). Returns true when the
    /// screen changed and the caller should repaint. Mouse capture is
    /// best-effort: terminals that do not report mouse events simply never
    /// call this, and every keyboard path keeps working.
    ///
    /// Two drags share the left button and never overlap: a press on a panel
    /// **boundary** (the title row of the panel below) resizes the pair, a
    /// press anywhere **inside a panel body** reorders the stack. Boundaries
    /// are checked first, so the resize keeps its exact issue #22 behaviour.
    pub fn mouse(&mut self, m: MouseEvent) -> bool {
        // The help screen is modal: while it is up, the stack ignores mouse
        // input entirely.
        if self.show_help {
            return false;
        }
        match m.kind {
            // Motion with no button updates the hover highlight, or feeds an
            // active drag. Some terminals also report motion during a drag as
            // Moved, so it is routed to whichever drag is in progress.
            MouseEventKind::Moved => {
                if self.drag.is_some() {
                    return self.drag_to(m.row);
                }
                if self.reorder.is_some() {
                    if let Some(rd) = self.reorder.as_mut() {
                        rd.row = m.row;
                    }
                    return self.update_reorder_preview();
                }
                let hover = self.boundary_at(m.row);
                if hover == self.hover {
                    return false;
                }
                self.hover = hover;
                true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // Boundary first: resize the pair (#22).
                if let Some(i) = self.boundary_at(m.row) {
                    self.drag = Some(Drag {
                        boundary: i,
                        start_row: m.row,
                        start_top: self.panels[i].height,
                        start_bottom: self.panels[i + 1].height,
                    });
                    self.hover = Some(i);
                    return true;
                }
                // Otherwise a press inside a panel body starts a reorder
                // (#23). The view identifies the panel across the move.
                if let Some(i) = self.panel_body_at(m.row) {
                    self.reorder = Some(ReorderDrag {
                        view: self.panels[i].view,
                        row: m.row,
                        preview: None,
                    });
                    return true;
                }
                false
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.drag.is_some() {
                    return self.drag_to(m.row);
                }
                if let Some(rd) = self.reorder.as_mut() {
                    rd.row = m.row;
                }
                self.update_reorder_preview()
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let resized = self.drag.take().is_some();
                let reordered = self.commit_reorder();
                resized || reordered
            }
            _ => false,
        }
    }

    /// Move the dragged boundary so it sits under screen row `row`. Both
    /// panels of the pair keep their sum; each is clamped to
    /// [`MIN_PANEL_H`], and the panel above to the content area. Returns
    /// false when nothing changed (clamped, or no drag in progress).
    fn drag_to(&mut self, row: u16) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let i = drag.boundary;
        if i + 1 >= self.panels.len() {
            // The stack changed under the pointer mid-drag (a panel was
            // toggled off): the boundary is gone, drop the drag.
            self.drag = None;
            return false;
        }
        let lo = i32::from(MIN_PANEL_H);
        let hi = i32::from(self.content_h.saturating_sub(MIN_PANEL_H))
            .min(i32::from(drag.start_top) + i32::from(drag.start_bottom) - i32::from(MIN_PANEL_H))
            .max(lo);
        let delta = i32::from(row) - i32::from(drag.start_row);
        let new_top = (i32::from(drag.start_top) + delta).clamp(lo, hi) as u16;
        let new_bottom = drag.start_top + drag.start_bottom - new_top;
        if (self.panels[i].height, self.panels[i + 1].height) == (new_top, new_bottom) {
            return false;
        }
        self.panels[i].height = new_top;
        self.panels[i + 1].height = new_bottom;
        true
    }

    /// Select the next panel in the stack (`Tab`), wrapping around. With no
    /// selection yet, selects the first panel. Returns whether the selection
    /// changed and the screen needs a repaint.
    pub fn select_next(&mut self) -> bool {
        self.select_panel(true)
    }

    /// Select the previous panel in the stack (`Shift+Tab`), wrapping around.
    /// With no selection yet, selects the last panel.
    pub fn select_prev(&mut self) -> bool {
        self.select_panel(false)
    }

    /// Shared walk behind `select_next`/`select_prev`: with no selection yet,
    /// `forward` starts at the first panel and `backward` at the last.
    fn select_panel(&mut self, forward: bool) -> bool {
        let n = self.panels.len();
        if n == 0 {
            return false;
        }
        let cur = self
            .active
            .and_then(|v| self.panels.iter().position(|p| p.view == v));
        let next = match cur {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if forward => 0,
            None => n - 1,
        };
        self.active = Some(self.panels[next].view);
        true
    }

    /// Move the selected panel one slot up (`up == true`) or down in the
    /// stack — the keyboard fallback for the mouse reorder (issue #23). No-op
    /// when nothing is selected, the selected panel is gone, or it is already
    /// at the edge. Returns whether the stack changed.
    pub fn move_active(&mut self, up: bool) -> bool {
        let Some(view) = self.active else {
            return false;
        };
        let Some(i) = self.panels.iter().position(|p| p.view == view) else {
            // The selected panel was toggled off: drop the stale selection.
            self.active = None;
            return false;
        };
        if up && i == 0 {
            return false;
        }
        if !up && i + 1 >= self.panels.len() {
            return false;
        }
        let target = if up { i - 1 } else { i + 1 };
        let panel = self.panels.remove(i);
        self.panels.insert(target, panel);
        true
    }

    /// Move the selected panel one column left or right (issue #21). No-op if
    /// no panel is selected, the panel is gone, or it is already at the edge
    /// of the requested column count. The draw clamps columns to what fits the
    /// width, so a panel moved past a narrow terminal's columns still renders
    /// in the last visible one. Returns whether the stack changed.
    pub fn move_active_column(&mut self, right: bool) -> bool {
        let Some(view) = self.active else {
            return false;
        };
        let Some(panel) = self.panels.iter_mut().find(|p| p.view == view) else {
            // The selected panel was toggled off: drop the stale selection.
            self.active = None;
            return false;
        };
        let last = self.columns.saturating_sub(1);
        if right {
            if panel.column >= last {
                return false;
            }
            panel.column += 1;
        } else if panel.column == 0 {
            return false;
        } else {
            panel.column -= 1;
        }
        true
    }

    /// Cycle the requested column count 1 -> 2 -> 3 -> 1 (issue #21) and
    /// re-split the stack evenly across the new count, so `|` always does
    /// something visible. Stack order is preserved and the earlier columns
    /// take the extra panels when the count does not divide evenly. The draw
    /// clamps the result to the columns the terminal width and the panel count
    /// allow, so on a narrow screen the panels simply stack as before.
    /// Ctrl+Left/Right fine-tunes which column a panel sits in afterwards.
    pub fn cycle_columns(&mut self) -> bool {
        self.columns = if self.columns >= MAX_COLUMNS {
            1
        } else {
            self.columns + 1
        };
        // Re-split even: without this every panel would still be parked in
        // column 0 and the split would look like a no-op until a panel was
        // moved by hand.
        let cols = self.columns;
        let n = self.panels.len();
        for (i, p) in self.panels.iter_mut().enumerate() {
            p.column = if cols > 1 && n > 0 { i * cols / n } else { 0 };
        }
        true
    }

    /// Index of the panel whose area contains screen row `row`, ignoring the
    /// title row so a boundary drag is never confused with a panel grab. None
    /// for the header, footer, clipped panels, and the title row itself.
    fn panel_body_at(&self, row: u16) -> Option<usize> {
        self.panels
            .iter()
            .position(|p| p.rect.height > 0 && row > p.rect.y && row < p.rect.y + p.rect.height)
    }

    /// Insertion target for a reorder drag whose pointer is at `row`: the
    /// index of the panel under the pointer, or `None` when the pointer is
    /// over the dragged panel or outside the stack. Releasing the drag moves
    /// the panel to this index, which places it correctly whether it moved up
    /// or down (removing the dragged panel first shifts the indices).
    fn reorder_target(&self, row: u16, drag_view: View) -> Option<usize> {
        let drag_idx = self.panels.iter().position(|p| p.view == drag_view)?;
        let j = self
            .panels
            .iter()
            .position(|p| p.rect.height > 0 && row >= p.rect.y && row < p.rect.y + p.rect.height)?;
        if j == drag_idx { None } else { Some(j) }
    }

    /// Recompute the reorder drag's preview target after a motion event.
    /// Returns true when the preview changed and the screen needs a repaint.
    fn update_reorder_preview(&mut self) -> bool {
        let Some(rd) = self.reorder else {
            return false;
        };
        let target = self.reorder_target(rd.row, rd.view);
        if target == rd.preview {
            return false;
        }
        if let Some(rd) = self.reorder.as_mut() {
            rd.preview = target;
        }
        true
    }

    /// Drop the reorder drag, moving the dragged panel to its preview target.
    /// Returns whether the stack changed.
    fn commit_reorder(&mut self) -> bool {
        let Some(rd) = self.reorder.take() else {
            return false;
        };
        let Some(target) = rd.preview else {
            return false;
        };
        let Some(drag_idx) = self.panels.iter().position(|p| p.view == rd.view) else {
            return false;
        };
        if target == drag_idx {
            return false;
        }
        let panel = self.panels.remove(drag_idx);
        let new_index = target.min(self.panels.len());
        self.panels.insert(new_index, panel);
        true
    }

    pub fn push_history(&mut self, snap: &Option<Snapshot>) {
        let Some(s) = snap else { return };
        let dt = self.interval.load(Ordering::Relaxed) as f64 / 1000.0;
        self.long.update(dt, s.cpu.total, &s.cpu.per_core);
        self.peaks.update(s);
        let push = |q: &mut VecDeque<u64>, v: u64| {
            if q.len() == HIST {
                q.pop_front();
            }
            q.push_back(v);
        };
        push(&mut self.hist_cpu, (s.cpu.total * 100.0) as u64);
        let mem_pct = s
            .mem
            .used_kb
            .checked_mul(100)
            .and_then(|v| v.checked_div(s.mem.total_kb))
            .unwrap_or(0);
        push(&mut self.hist_mem, mem_pct);
        push(
            &mut self.hist_net_rx,
            s.net.iter().map(|d| d.rx_bps as u64).sum(),
        );
        push(
            &mut self.hist_net_tx,
            s.net.iter().map(|d| d.tx_bps as u64).sum(),
        );
        push(
            &mut self.hist_disk_r,
            s.disk.iter().map(|d| d.read_bps as u64).sum(),
        );
        push(
            &mut self.hist_disk_w,
            s.disk.iter().map(|d| d.write_bps as u64).sum(),
        );
        push(&mut self.hist_ctxt, s.kernel.ctxt_per_sec as u64);
        push(&mut self.hist_intr, s.kernel.intr_per_sec as u64);
        push(&mut self.hist_fork, s.kernel.forks_per_sec as u64);
    }

    /// Lay out `idxs` (panel indexes, in stack order) as a vertical stack in
    /// `area`: each panel takes its reserved height, clipped at the bottom
    /// edge. When `fill` is set the panel takes the whole area instead (the
    /// lone-panel case). Returns how many panels fell off the bottom.
    fn layout_stack(&mut self, idxs: &[usize], area: Rect, fill: bool) -> usize {
        let mut hidden = 0usize;
        let mut used = 0u16;
        let mut y = area.y;
        for &i in idxs {
            let h = if fill {
                area.height
            } else {
                self.panels[i].height
            };
            if !fill && used + h > area.height {
                self.panels[i].rect = Rect::default();
                hidden += 1;
                continue;
            }
            self.panels[i].rect = Rect::new(area.x, y, area.width, h);
            used += h;
            y += h;
        }
        hidden
    }

    /// The number of columns to actually render: the requested count clamped
    /// by the panel count (so no column is left empty) and by the terminal
    /// width, so a column is never narrower than [`MIN_COL_W`]. Issue #21.
    fn effective_columns(&self, width: u16) -> usize {
        let by_width = ((width / MIN_COL_W) as usize).max(1);
        self.columns.min(self.panels.len()).min(by_width).max(1)
    }

    pub fn draw(&mut self, f: &mut Frame, snap: &Option<Snapshot>) {
        let [header, content, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(f.area());
        self.content_h = content.height;
        // Panel stack, nmon style: every enabled panel takes its reserved
        // height in stack order; panels past the bottom edge of their column
        // are clipped and counted so the header can flag them. A lone panel
        // takes the whole content area, so the startup screen and --view/
        // --cycle output look exactly like the old single view.
        //
        // Issue #19: heights are fixed reservations — a resize re-clips the
        // stack (panels appear or disappear as rows become available) but
        // never reflows a surviving panel; taller content scrolls inside it.
        // nmon clips everything below the first panel that does not fit;
        // mtmon skips that panel and keeps drawing shorter ones that still
        // fit (documented divergence).
        //
        // Issue #21: with more than one column requested and the width to
        // spare, the stack splits into equal-width columns and each column
        // stacks its own panels vertically.
        //
        // Reset the pixel-graph anchor every frame: draw_cpu re-anchors it if
        // the CPU panel is drawn, so a moved or clipped CPU panel can never
        // leave the overlay stranded on the old rect.
        self.graph_rect = Rect::default();
        let mut hidden = 0usize;
        if self.panels.len() == 1 {
            self.layout_stack(&[0], content, true);
        } else {
            let cols = self.effective_columns(content.width);
            if cols <= 1 {
                let idxs: Vec<usize> = (0..self.panels.len()).collect();
                hidden = self.layout_stack(&idxs, content, false);
            } else {
                let col_w = content.width / cols as u16;
                for c in 0..cols {
                    let x = content.x + c as u16 * col_w;
                    // The last column absorbs the rounding remainder.
                    let w = if c + 1 == cols {
                        content.x + content.width - x
                    } else {
                        col_w
                    };
                    let area = Rect::new(x, content.y, w, content.height);
                    // Panels parked past the last rendered column stack into
                    // it instead of vanishing on a narrow terminal.
                    let idxs: Vec<usize> = (0..self.panels.len())
                        .filter(|&i| self.panels[i].column.min(cols - 1) == c)
                        .collect();
                    hidden += self.layout_stack(&idxs, area, false);
                }
            }
        }
        self.draw_header(f, header, snap, hidden);
        for i in 0..self.panels.len() {
            let panel = self.panels[i];
            if panel.rect.height > 0 {
                self.draw_panel(f, panel.view, panel.rect, snap);
            }
        }
        self.draw_active_feedback(f);
        self.draw_reorder_feedback(f);
        self.draw_boundary_feedback(f);
        self.draw_footer(f, footer);
        if self.show_help {
            self.draw_help(f);
        }
        if self.bw {
            strip_colors(f);
        }
    }

    /// Dispatch one panel of the stack to its draw function.
    fn draw_panel(&mut self, f: &mut Frame, view: View, area: Rect, snap: &Option<Snapshot>) {
        match view {
            View::Cpu => self.draw_cpu(f, area, snap),
            View::Mem => self.draw_mem(f, area, snap),
            View::Mhz => self.draw_mhz(f, area, snap),
            View::Net => self.draw_net(f, area, snap),
            View::Nfs => self.draw_nfs(f, area, snap),
            View::Disk => self.draw_disk(f, area, snap),
            View::Diskmap => self.draw_diskmap(f, area, snap),
            View::DiskGroups => self.draw_dgroups(f, area, snap),
            View::Filesystem => self.draw_fs(f, area, snap),
            View::Proc => self.draw_proc(f, area, snap),
            View::Kernel => self.draw_kernel(f, area, snap),
        }
    }

    /// Selection highlight for the active panel (issue #23): tint its title
    /// row so the `[`/`]` keyboard reorder and the mouse grab have an obvious
    /// target. Drawn before the boundary feedback so a transient hover or
    /// drag tint takes precedence on a shared row. In `bw` mode the tint is
    /// stripped with the rest of the colours.
    fn draw_active_feedback(&self, f: &mut Frame) {
        let Some(view) = self.active else {
            return;
        };
        let Some(p) = self
            .panels
            .iter()
            .find(|p| p.view == view && p.rect.height > 0)
        else {
            return;
        };
        let buf = f.buffer_mut();
        for x in p.rect.left()..p.rect.right() {
            if let Some(cell) = buf.cell_mut((x, p.rect.y)) {
                cell.bg = Color::Blue;
            }
        }
    }

    /// Drop-target preview for a reorder drag (issue #23): tint the title row
    /// of the panel the pointer is over, so the user sees where the dragged
    /// panel will land before releasing. Only drawn while a reorder drag is
    /// in progress with a valid target.
    fn draw_reorder_feedback(&self, f: &mut Frame) {
        let Some(rd) = self.reorder else {
            return;
        };
        let Some(j) = rd.preview else {
            return;
        };
        let Some(p) = self.panels.get(j) else {
            return;
        };
        if p.rect.height == 0 {
            return;
        }
        let buf = f.buffer_mut();
        for x in p.rect.left()..p.rect.right() {
            if let Some(cell) = buf.cell_mut((x, p.rect.y)) {
                cell.bg = Color::Green;
            }
        }
    }

    /// Hover/drag feedback for panel boundaries (issue #22): tint the
    /// boundary row — the title row of the panel below the boundary — so the
    /// drag target is visible. In `bw` mode the tint is stripped with the
    /// rest of the colours; that is the one mode without feedback.
    fn draw_boundary_feedback(&self, f: &mut Frame) {
        let Some(i) = self.drag.map(|d| d.boundary).or(self.hover) else {
            return;
        };
        let Some(row) = self.boundary_row(i) else {
            return;
        };
        let buf = f.buffer_mut();
        for x in 0..buf.area().width {
            if let Some(cell) = buf.cell_mut((x, row)) {
                cell.bg = Color::DarkGray;
            }
        }
    }

    fn draw_header(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>, hidden: usize) {
        let (up, load) = match snap {
            Some(s) => (
                fmt_dur(s.uptime_secs),
                format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]),
            ),
            None => ("-".to_string(), "-".to_string()),
        };
        let iv = format!(
            "{:.1}",
            self.interval.load(Ordering::Relaxed) as f64 / 1000.0
        );
        // Breadcrumb: the enabled panels in stack order; panels clipped by
        // the bottom edge are counted (`▼N`) instead of drawn, the way nmon
        // warns when its stack runs out of rows.
        let mut breadcrumb: String = self
            .panels
            .iter()
            .map(|p| p.view.name())
            .collect::<Vec<_>>()
            .join(" ");
        if hidden > 0 {
            breadcrumb.push_str(&format!(" ▼{hidden}"));
        }
        // Width budget: " host " + "up ..  " + "load ..  " + "interval ..s  "
        // + "{breadcrumb} " adds fixed chars of chrome around the variables.
        const CHROME_W: usize = 27;
        let used: usize = self.host.chars().count()
            + up.chars().count()
            + load.chars().count()
            + iv.chars().count()
            + breadcrumb.chars().count()
            + CHROME_W;
        if used <= area.width as usize {
            let line = Line::from(vec![
                Span::styled(
                    format!(" {} ", self.host),
                    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("up {up}  "), DIM),
                Span::styled(format!("load {load}  "), DIM),
                Span::styled(format!("interval {iv}s  "), DIM),
                Span::styled(
                    format!("{breadcrumb} "),
                    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ),
            ]);
            f.render_widget(Paragraph::new(line), area);
        } else {
            // Narrow terminal: the chrome would push the breadcrumb off the
            // right edge, so show the breadcrumb alone.
            let line = Line::from(Span::styled(
                format!(" {breadcrumb} "),
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ));
            f.render_widget(Paragraph::new(line), area);
        }
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) {
        let mut spans = vec![Span::styled(
            " c:cpu  m:mem  M:MHz  n:net  N:nfs  d:disk  o:map  G:groups  j:fs  p:procs  k:kernel  s:sort  g:gfx  +/-:interval  h:help  q:quit ",
            DIM,
        )];
        if let Some((path, written, total, failed)) = &self.cap {
            let style = if *failed {
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Red)
            };
            spans.push(Span::styled(" ", DIM));
            spans.push(Span::styled(
                format!("● REC {path} {written}/{total}"),
                style,
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn draw_help(&mut self, f: &mut Frame) {
        const KEYS: [(&str, &str); 41] = [
            ("c", "toggle the cpu panel"),
            ("C", "cpu wide view: one bar per core, all cores on screen"),
            ("l", "long-term 1/5/15 minute cpu averages (cpu panel)"),
            ("m", "toggle the memory panel"),
            ("H", "show or hide the memory history graph"),
            ("M", "toggle the per-core MHz panel"),
            ("n", "toggle the network panel"),
            ("N", "toggle the nfs panel"),
            ("d", "toggle the disk panel"),
            ("o", "toggle the disk %busy map"),
            ("G", "toggle disk groups (needs -g <file> or -g auto)"),
            ("j", "toggle the filesystem panel"),
            ("p / t", "toggle the process panel"),
            ("k", "toggle the kernel panel"),
            (
                "mouse",
                "drag a panel to reorder it; drag a border row to resize",
            ),
            ("Tab", "select the next panel (Shift+Tab: previous)"),
            ("[ / ]", "move the selected panel up / down in the stack"),
            ("|", "split the stack into 2 or 3 columns (cycles)"),
            (
                "Ctrl+Left / Ctrl+Right",
                "move the selected panel between columns",
            ),
            ("s", "cycle process sort: nice, cpu, memory, i-o"),
            (
                "1 3 4 5",
                "sort processes: nice, cpu, memory, i-o (process panel)",
            ),
            ("u", "show command lines instead of columns (process panel)"),
            ("g", "toggle pixel graphics (kitty protocol)"),
            ("b", "monochrome: strip colours (calmer on slow links)"),
            ("B", "toggle panel borders"),
            (".", "hide idle disks and processes"),
            ("space", "refresh the screen now"),
            ("0", "reset the peak values"),
            (
                "v",
                "toggle auto cycling: solo each panel in turn (default 60s)",
            ),
            ("+ / =", "slower sampling (interval x2)"),
            ("-", "faster sampling (interval /2)"),
            ("h / ?", "toggle this help"),
            ("Up / Down", "scroll help or process list"),
            ("PgUp / PgDn", "scroll process list by page"),
            ("Home / End", "jump to start / end of process list"),
            ("q", "quit (or close this help)"),
            ("Ctrl-C", "quit"),
            ("", ""),
            ("-i <secs>", "set sampling interval at startup (0.2-10s)"),
            ("--view <name>", "solo a panel at startup"),
            ("--cycle <secs>", "auto-cycle: solo one panel at a time"),
        ];

        let key_w = KEYS.iter().map(|(k, _)| k.len()).max().unwrap_or(8);
        let desc_w = KEYS.iter().map(|(_, d)| d.len()).max().unwrap_or(30) as u16;
        let h = KEYS.len() as u16 + 2;
        let w = key_w as u16 + desc_w + 6;
        let area = Rect {
            x: f.area()
                .x
                .saturating_add(f.area().width.saturating_sub(w) / 2),
            y: f.area()
                .y
                .saturating_add(f.area().height.saturating_sub(h) / 2),
            width: w.min(f.area().width),
            height: h.min(f.area().height),
        };

        // Block::inner is pure, so the scroll bounds and the position-carrying
        // title are known before the block is rendered.
        let inner = panel("", self.no_box).inner(area);
        let total = KEYS.len();
        self.help_rows = inner.height as usize;
        let max_scroll = total.saturating_sub(inner.height as usize) as u16;
        self.help_scroll = self.help_scroll.min(max_scroll);
        let title = if max_scroll > 0 {
            format!(
                " mtmon help  {}-{}/{} ",
                self.help_scroll as usize + 1,
                (self.help_scroll as usize + inner.height as usize).min(total),
                total
            )
        } else {
            " mtmon help ".to_string()
        };
        let block = panel(title, self.no_box);
        // The modal is drawn over the stack, and ratatui does not clear cells
        // between widgets — so without this the panel behind shows through
        // every gap between help lines. Most visibly on the cpu panel, whose
        // core bars are the densest fill in the app. Reset to the terminal
        // default rather than a fixed colour so light themes still read.
        f.render_widget(Clear, area);
        f.render_widget(block, area);

        let lines: Vec<Line> = KEYS
            .iter()
            .skip(self.help_scroll as usize)
            .take(inner.height as usize)
            .map(|(k, d)| {
                Line::from(vec![
                    Span::styled(format!(" {k:<key_w$}  "), LABEL),
                    Span::raw(*d),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_cpu(&mut self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        // 7 = 2 border rows + sparkline (2) + total line + breakdown bar +
        // breakdown numbers. The sparkline height is pinned so `graph_rect`
        // (and therefore the pixel graph) never changes size.
        let [top, cores] =
            Layout::vertical([Constraint::Length(7), Constraint::Min(0)]).areas(area);

        let total = snap.as_ref().map(|s| s.cpu.total).unwrap_or(0.0);
        let peak = self.peaks.cpu;
        let block = panel(format!(" cpu {total:.1}%  peak {peak:.1}% "), self.no_box);
        let inner = block.inner(top);
        f.render_widget(block, top);
        let [spark, lbl, cbar, cnum] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        self.graph_rect = spark;
        if !self.graphics {
            let data: Vec<u64> = self.hist_cpu.iter().copied().collect();
            f.render_widget(Sparkline::default().data(data), spark);
        }
        let mut total_line = vec![
            Span::styled(" total ", LABEL),
            Span::styled(
                format!("{total:5.1}%   "),
                Style::new().fg(pct_color(total)),
            ),
        ];
        if self.long_avg {
            total_line.push(Span::styled(format!("  {}   ", self.long.fmt_total()), DIM));
        }
        let load = snap
            .as_ref()
            .map(|s| format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]))
            .unwrap_or_else(|| "- - -".to_string());
        total_line.push(Span::styled(" load ", LABEL));
        total_line.push(Span::raw(load));
        f.render_widget(Paragraph::new(Line::from(total_line)), lbl);

        let parts = snap.as_ref().map(|s| s.cpu.parts).unwrap_or_default();
        f.render_widget(
            Paragraph::new(cpu_stacked_bar(&parts, cbar.width as usize)),
            cbar,
        );
        f.render_widget(Paragraph::new(cpu_parts_line(&parts)), cnum);

        let per_core: Vec<f64> = snap
            .as_ref()
            .map(|s| s.cpu.per_core.clone())
            .unwrap_or_default();
        if self.cpu_wide {
            self.draw_cpu_wide(f, cores, &per_core);
        } else {
            self.draw_cpu_list(f, cores, &per_core);
        }
    }

    /// One line per core: index, bar, instantaneous %, and (with `l`) the
    /// rolling 1-minute average.
    fn draw_cpu_list(&self, f: &mut Frame, area: Rect, per_core: &[f64]) {
        let title = if self.long_avg {
            " cores  (inst / 1m avg) "
        } else {
            " cores "
        };
        let block = panel(title.to_string(), self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        // Bar budget: the `cpuNNN ` label + ` NN.N%` column costs 14 chars;
        // the `  avg NN.N%` long-average column costs 12 more.
        const LABEL_PCT_W: u16 = 14;
        const AVG_COL_W: u16 = 12;
        let avg_w = if self.long_avg { AVG_COL_W } else { 0 };
        let bar_w = inner.width.saturating_sub(LABEL_PCT_W + avg_w) as usize;
        let mut lines: Vec<Line> = per_core
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut spans = vec![
                    Span::styled(format!("cpu{i:<3} "), DIM),
                    Span::styled(pct_bar(*p, bar_w), Style::new().fg(pct_color(*p))),
                    Span::styled(format!(" {:>5.1}%", p), Style::new().fg(pct_color(*p))),
                ];
                if self.long_avg {
                    let a = self.long.per_core.get(i).map(|a| a[0]).unwrap_or(0.0);
                    spans.push(Span::styled(format!("  avg {:>5.1}%", nz(a)), DIM));
                }
                Line::from(spans)
            })
            .collect();
        if inner.height > 0 && lines.len() > inner.height as usize {
            let extra = lines.len() - inner.height as usize;
            lines.truncate(inner.height as usize - 1);
            lines.push(Line::from(Span::styled(
                format!("... +{extra} more cores"),
                DIM,
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    /// nmon's `C` view: every core as a thin vertical bar with several cores
    /// sharing a row, so a 128-core box still fits on one screen.
    fn draw_cpu_wide(&self, f: &mut Frame, area: Rect, per_core: &[f64]) {
        let block = panel(format!(" cpu wide  {} cores ", per_core.len()), self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        if per_core.is_empty() {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        }
        // one column = 3-char bar (centred on col 2) + 2 blank gutters
        const COL: usize = 5;
        // cap bar rows per group so a few cores do not get absurdly tall bars
        const MAX_BAR_H: usize = 12;
        let label_rows = if self.long_avg { 3 } else { 2 };
        let cols = (inner.width as usize / COL).max(1);
        let groups: Vec<&[f64]> = per_core.chunks(cols).collect();
        // each group costs `h` bar rows plus its label rows
        let h = (inner.height as usize)
            .saturating_sub(groups.len() * label_rows)
            .div_euclid(groups.len())
            .clamp(1, MAX_BAR_H);

        let mut lines: Vec<Line> = Vec::new();
        for (g, group) in groups.iter().enumerate() {
            let base = g * cols;
            for r in (0..h).rev() {
                lines.push(Line::from(
                    group
                        .iter()
                        .map(|p| Span::styled(wide_cell(*p, h, r), Style::new().fg(pct_color(*p))))
                        .collect::<Vec<_>>(),
                ));
            }
            lines.push(Line::from(
                group
                    .iter()
                    .enumerate()
                    .map(|(i, _)| Span::styled(format!(" {:>3} ", base + i), DIM))
                    .collect::<Vec<_>>(),
            ));
            lines.push(Line::from(
                group
                    .iter()
                    .map(|p| {
                        Span::styled(
                            format!("{:^5}", format!("{:.0}", nz(*p))),
                            Style::new().fg(pct_color(*p)),
                        )
                    })
                    .collect::<Vec<_>>(),
            ));
            if self.long_avg {
                lines.push(Line::from(
                    group
                        .iter()
                        .enumerate()
                        .map(|(i, _)| {
                            let a = self
                                .long
                                .per_core
                                .get(base + i)
                                .map(|a| a[0])
                                .unwrap_or(0.0);
                            Span::styled(format!("{:^5}", format!("{:.0}", nz(a))), DIM)
                        })
                        .collect::<Vec<_>>(),
                ));
            }
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_mem(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" memory ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        let m = &s.mem;
        let v = &s.vmstat;
        // `used  `/`cache  `/`swap  ` labels plus the right-hand `NNN / NNN`
        // values leave 26 columns for the bars (the KB width varies, so this
        // is a budget, not a measure).
        const FLANK_W: u16 = 26;
        let bar_w = inner.width.saturating_sub(FLANK_W) as usize;
        let pct_of_total = |kb: u64| {
            if m.total_kb > 0 {
                kb as f64 * 100.0 / m.total_kb as f64
            } else {
                0.0
            }
        };
        let bar = |label: &'static str, pct: f64, value: String| {
            Line::from(vec![
                Span::styled(label, LABEL),
                Span::styled(pct_bar(pct, bar_w), Style::new().fg(pct_color(pct))),
                Span::raw(format!("  {value}")),
            ])
        };

        // `H` shows or hides the rolling history. It gets its own row above
        // the bars rather than sharing one with the CPU panel's pixel graph.
        let (spark, body) = if self.mem_history {
            let [a, b] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
            (Some(a), b)
        } else {
            (None, inner)
        };
        if let Some(a) = spark {
            let data: Vec<u64> = self.hist_mem.iter().copied().collect();
            f.render_widget(Sparkline::default().data(data), a);
        }

        // `used` and `cache` are both needed to read the machine: on a
        // cache-heavy host `used` alone looks idle while most of RAM is in
        // page cache, which the kernel will hand back on demand.
        let cache = m.cache_kb();
        let mut lines = vec![bar(
            "used  ",
            pct_of_total(m.used_kb),
            format!("{}/{}", fmt_kb(m.used_kb), fmt_kb(m.total_kb)),
        )];
        lines.push(bar("cache ", pct_of_total(cache), fmt_kb(cache)));
        if m.swap_total_kb > 0 {
            lines.push(bar(
                "swap  ",
                m.swap_used_kb as f64 * 100.0 / m.swap_total_kb as f64,
                format!("{}/{}", fmt_kb(m.swap_used_kb), fmt_kb(m.swap_total_kb)),
            ));
        } else {
            lines.push(Line::from(Span::styled("swap  none", DIM)));
        }
        // Paging rates come before the detail grid: they are the only rows
        // that move every sample, so a panel clipped at the bottom loses
        // gauges rather than the numbers that actually change.
        lines.extend([
            Line::from(""),
            Line::from(vec![
                Span::styled("paging      ", LABEL),
                Span::raw(format!(
                    "read {:.0} KB/s   write {:.0} KB/s",
                    v.pgpgin_kb, v.pgpgout_kb
                )),
            ]),
            Line::from(vec![
                Span::styled("             ", DIM),
                Span::raw(format!(
                    "swapin {:.0} KB/s  swapout {:.0} KB/s",
                    v.pswpin_kb, v.pswpout_kb
                )),
            ]),
            Line::from(vec![
                Span::styled("             ", DIM),
                Span::raw(format!(
                    "scan {:.0} pg/s    steal {:.0} pg/s",
                    v.pgscan_ps, v.pgsteal_ps
                )),
            ]),
            Line::from(""),
        ]);
        // Detail grid: two columns so the static gauges stop costing a row
        // each. A narrow or split panel keeps the six that still fit the
        // reserved height instead of wrapping into a taller single column.
        const COL_W: usize = 26; // 13-char label + 11-char value + 2 gap
        let two_col = body.width as usize >= COL_W * 2;
        let gauges: [(&str, String); 12] = [
            ("Total", fmt_kb(m.total_kb)),
            ("Used", fmt_kb(m.used_kb)),
            ("Available", fmt_kb(m.avail_kb)),
            ("Buffers", fmt_kb(m.buffers_kb)),
            ("Cached", fmt_kb(m.cached_kb)),
            ("SReclaimable", fmt_kb(m.sreclaim_kb)),
            ("SUnreclaim", fmt_kb(m.sunreclaim_kb)),
            ("Dirty", fmt_kb(m.dirty_kb)),
            ("Writeback", fmt_kb(m.writeback_kb)),
            ("Mapped", fmt_kb(m.mapped_kb)),
            ("Commit_AS", fmt_kb(m.committed_as_kb)),
            ("PageTables", fmt_kb(m.pagetables_kb)),
        ];
        let shown: Vec<(&str, String)> = if two_col {
            gauges.to_vec()
        } else {
            gauges
                .into_iter()
                .filter(|(label, _)| {
                    matches!(
                        *label,
                        "Total" | "Used" | "Available" | "Cached" | "Dirty" | "Commit_AS"
                    )
                })
                .collect()
        };
        for pair in shown.chunks(2) {
            let (l1, v1) = &pair[0];
            let mut text = format!("{l1:<13}{v1:<11}");
            if let Some((l2, v2)) = pair.get(1) {
                text.push_str(&format!("{l2:<13}{v2:<11}"));
            }
            lines.push(Line::from(Span::raw(text)));
        }
        if m.huge_total > 0 {
            lines.push(kv(
                "hugepages",
                &format!(
                    "{} total  {} free  {} rsvd  ({} kB pages)",
                    m.huge_total, m.huge_free, m.huge_rsvd, m.huge_size_kb
                ),
            ));
        }
        f.render_widget(Paragraph::new(lines), body);
    }

    /// nmon `M` view: current vs maximum frequency for every core.
    fn draw_mhz(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" MHz ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        if s.freqs.is_empty() {
            f.render_widget(
                Paragraph::new(" no frequency data (cpufreq unavailable)"),
                inner,
            );
            return;
        }
        // `cpuNNN ` labels plus the `NNNN / NNNN MHz` values leave 26 columns
        // for the bars.
        const FLANK_W: u16 = 26;
        let bar_w = inner.width.saturating_sub(FLANK_W) as usize;
        let mut lines: Vec<Line> = s
            .freqs
            .iter()
            .enumerate()
            .map(|(i, fr)| {
                let pct = if fr.max_mhz > 0 {
                    fr.mhz as f64 * 100.0 / fr.max_mhz as f64
                } else {
                    0.0
                };
                let val = if fr.max_mhz > 0 {
                    format!("  {:>4} / {:>4} MHz", fr.mhz, fr.max_mhz)
                } else {
                    format!("  {:>4} MHz", fr.mhz)
                };
                Line::from(vec![
                    Span::styled(format!("cpu{i:<3} "), DIM),
                    Span::styled(pct_bar(pct, bar_w), LABEL),
                    Span::raw(val),
                ])
            })
            .collect();
        if inner.height > 0 && lines.len() > inner.height as usize {
            let extra = lines.len() - inner.height as usize;
            lines.truncate(inner.height as usize - 1);
            lines.push(Line::from(Span::styled(
                format!("... +{extra} more cores"),
                DIM,
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_net(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        // Interfaces with any error/drop/collision counters set get an
        // extra table, like nmon's error section.
        let err_devs: Vec<&net::NetDev> = snap
            .as_ref()
            .map(|s| s.net.iter().filter(|d| d.errs.any()).collect())
            .unwrap_or_default();
        let more = err_devs.len() > 8;
        let err_h = if err_devs.is_empty() {
            0
        } else {
            3 + err_devs.len().min(8) as u16 + u16::from(more)
        };
        let [devs, tcpudp, errs, rx, tx] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(6),
            Constraint::Length(err_h),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .areas(area);

        let block = panel(" network ", self.no_box);
        let inner = block.inner(devs);
        f.render_widget(block, devs);
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<14}{:>13}{:>13}{:>14}{:>14}",
                "iface", "rx", "tx", "rx peak", "tx peak"
            ),
            DIM,
        ))];
        if let Some(s) = snap {
            for d in &s.net {
                let rxp = self.peaks.net_rx.get(&d.name).copied().unwrap_or(0.0);
                let txp = self.peaks.net_tx.get(&d.name).copied().unwrap_or(0.0);
                lines.push(Line::from(format!(
                    "{:<14}{:>13}{:>13}{:>14}{:>14}",
                    truncate(&d.name, 14),
                    fmt_rate(d.rx_bps),
                    fmt_rate(d.tx_bps),
                    fmt_rate(rxp),
                    fmt_rate(txp)
                )));
            }
        }
        f.render_widget(Paragraph::new(lines), inner);

        self.draw_tcpudp(f, tcpudp, snap);
        if !err_devs.is_empty() {
            self.draw_net_errors(f, errs, &err_devs, more);
        }

        for (area, hist, title) in [
            (rx, &self.hist_net_rx, " rx total "),
            (tx, &self.hist_net_tx, " tx total "),
        ] {
            let block = panel(title, self.no_box);
            let inner = block.inner(area);
            f.render_widget(block, area);
            let data: Vec<u64> = hist.iter().copied().collect();
            f.render_widget(Sparkline::default().data(data), inner);
        }
    }

    fn draw_tcpudp(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" tcp/udp/sockets ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else { return };
        let t = s.tcpudp.raw;
        let sk = s.sockstat;
        let lines = vec![
            Line::from(format!(
                "TCP   estab {:>6}   active {:>9}   passive {:>9}   attempts {:>7}",
                t.tcp_curr_estab, t.tcp_active_opens, t.tcp_passive_opens, t.tcp_attempt_fails
            )),
            Line::from(format!(
                "      segs in {:>9.0}/s   out {:>9.0}/s   retrans {:>7} ({:.1}/s)",
                s.tcpudp.tcp_in_segs_per_sec,
                s.tcpudp.tcp_out_segs_per_sec,
                t.tcp_retrans_segs,
                s.tcpudp.tcp_retrans_per_sec
            )),
            Line::from(format!(
                "UDP   in {:>9} ({:.0}/s)   out {:>9} ({:.0}/s)   noport {:>6}   err {:>4}",
                t.udp_in_datagrams,
                s.tcpudp.udp_in_per_sec,
                t.udp_out_datagrams,
                s.tcpudp.udp_out_per_sec,
                t.udp_no_ports,
                t.udp_in_errors
            )),
            Line::from(format!(
                "socks used {:>6}   tcp inuse {:>4} mem {:>6}   udp inuse {:>4} mem {:>5}",
                sk.sockets_used, sk.tcp_inuse, sk.tcp_mem, sk.udp_inuse, sk.udp_mem
            )),
        ];
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_net_errors(&self, f: &mut Frame, area: Rect, devs: &[&net::NetDev], more: bool) {
        let block = panel(" interface errors ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<10}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}",
                "iface",
                "iErr",
                "iDrop",
                "iFifo",
                "iFrame",
                "oErr",
                "oDrop",
                "oFifo",
                "oCarr",
                "oColl"
            ),
            DIM,
        ))];
        for d in devs.iter().take(8) {
            let e = &d.errs;
            let cell = |v: u64| {
                Span::styled(
                    format!("{v:>7}"),
                    if v > 0 {
                        Style::new().fg(Color::Red)
                    } else {
                        DIM
                    },
                )
            };
            lines.push(Line::from(vec![
                Span::styled(truncate(&d.name, 10), DIM),
                cell(e.ierrs),
                cell(e.idrop),
                cell(e.ififo),
                cell(e.iframe),
                cell(e.oerrs),
                cell(e.odrop),
                cell(e.ofifo),
                cell(e.ocarrier),
                cell(e.ocolls),
            ]));
        }
        if more {
            lines.push(Line::from(Span::styled(
                format!("... +{} more", devs.len() - 8),
                DIM,
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_nfs(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" NFS operations per second ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else {
            f.render_widget(
                Paragraph::new(Line::from("waiting for first sample...")),
                inner,
            );
            return;
        };
        let n = &s.nfs;
        if !n.v2_active && !n.v3_active && !n.v4c_active && !n.v4s_active {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from("NFS is not active on this host."),
                    Line::from(Span::styled(
                        "/proc/net/rpc/nfs and nfsd report no operation counters",
                        DIM,
                    )),
                ]),
                inner,
            );
            return;
        }

        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<13}{:>9}{:>9}  {:<13}{:>9}{:>9}",
                if n.v2_active { " NFSv2" } else { " NFSv2 off" },
                "client",
                "server",
                if n.v3_active { " NFSv3" } else { " NFSv3 off" },
                "client",
                "server"
            ),
            DIM,
        ))];
        for i in 0..nfs::V3_NAMES.len().max(nfs::V2_NAMES.len()) {
            let left = if n.v2_active && i < nfs::V2_NAMES.len() {
                format!(
                    "{:<13}{:>9.1}{:>9.1}",
                    nfs::V2_NAMES[i],
                    n.v2c.get(i).copied().unwrap_or(0.0),
                    n.v2s.get(i).copied().unwrap_or(0.0)
                )
            } else {
                String::new()
            };
            let right = if n.v3_active && i < nfs::V3_NAMES.len() {
                format!(
                    "{:<13}{:>9.1}{:>9.1}",
                    nfs::V3_NAMES[i],
                    n.v3c.get(i).copied().unwrap_or(0.0),
                    n.v3s.get(i).copied().unwrap_or(0.0)
                )
            } else {
                String::new()
            };
            lines.push(Line::from(vec![
                Span::raw(left),
                Span::raw("  "),
                Span::raw(right),
            ]));
        }
        if n.v2_active || n.v3_active {
            let left = if n.v2_active {
                format!(
                    "{:<13}{:>9.1}{:>9.1}",
                    "total",
                    n.v2c.iter().sum::<f64>(),
                    n.v2s.iter().sum::<f64>()
                )
            } else {
                String::new()
            };
            let right = if n.v3_active {
                format!(
                    "{:<13}{:>9.1}{:>9.1}",
                    "total",
                    n.v3c.iter().sum::<f64>(),
                    n.v3s.iter().sum::<f64>()
                )
            } else {
                String::new()
            };
            lines.push(Line::from(vec![
                Span::raw(left),
                Span::raw("  "),
                Span::raw(right),
            ]));
        }
        if n.v4c_active || n.v4s_active {
            let mut v4 = String::from("NFSv4:");
            if n.v4c_active {
                v4.push_str(&format!(" client {:.1}/s ({} ops)", n.v4c_rate, n.v4c_ops));
            }
            if n.v4s_active {
                v4.push_str(&format!(" server {:.1}/s ({} ops)", n.v4s_rate, n.v4s_ops));
            }
            lines.push(Line::from(v4));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_disk(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let [devs, rd, wr] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .areas(area);

        let block = panel(" disks ", self.no_box);
        let inner = block.inner(devs);
        f.render_widget(block, devs);
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<10}{:>12}{:>12}{:>8}{:>9}{:>6}{:>7}{:>9}",
                "device", "read", "write", "xfer/s", "await", "queue", "busy", "busy pk"
            ),
            DIM,
        ))];
        if let Some(s) = snap {
            for d in s
                .disk
                .iter()
                .filter(|d| !self.busy_only || d.busy_pct >= 1.0)
            {
                let peak = self.peaks.disk_busy.get(&d.name).copied().unwrap_or(0.0);
                lines.push(Line::from(format!(
                    "{:<10}{:>12}{:>12}{:>8.0}{:>8.1}ms{:>6.0}{:>6.1}%{:>8.1}%",
                    truncate(&d.name, 10),
                    fmt_rate(d.read_bps),
                    fmt_rate(d.write_bps),
                    d.iops,
                    d.await_ms,
                    d.queue,
                    d.busy_pct,
                    peak
                )));
            }
        }
        f.render_widget(Paragraph::new(lines), inner);

        for (area, hist, title) in [
            (rd, &self.hist_disk_r, " read total "),
            (wr, &self.hist_disk_w, " write total "),
        ] {
            let block = panel(title, self.no_box);
            let inner = block.inner(area);
            f.render_widget(block, area);
            let data: Vec<u64> = hist.iter().copied().collect();
            f.render_widget(Sparkline::default().data(data), inner);
        }
    }

    /// nmon `o` view: one character per disk indexed by %busy, 64 per row —
    /// a bird's-eye map that stays readable with hundreds of disks.
    fn draw_diskmap(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" disk %busy map ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        // nmon's ramp: index = %busy clamped to 0..=99.
        const RAMP: &[u8] = b"_____.....----------++++++++++oooooooooo0000000000OOOOOOOOOO8888888888XXXXXXXXXX##########@@@@@@@@@@*";
        let mut lines = vec![Line::from(Span::styled(
            " Key: @=90 #=80 X=70 8=60 O=50 0=40 o=30 +=20 -=10 .=5 _=0%",
            DIM,
        ))];
        match snap {
            Some(s) => {
                lines.push(Line::from(Span::styled(
                    format!(
                        " Disks={:<5} 0123456789012345678901234567890123456789012345678901234567890123",
                        s.disk.len()
                    ),
                    DIM,
                )));
                for row in s.disk.chunks(64) {
                    let spans: Vec<Span> = row
                        .iter()
                        .map(|d| {
                            let busy = (d.busy_pct as usize).clamp(0, RAMP.len() - 1);
                            Span::styled(
                                (RAMP[busy] as char).to_string(),
                                Style::new().fg(pct_color(d.busy_pct)),
                            )
                        })
                        .collect();
                    lines.push(Line::from(spans));
                }
            }
            None => lines.push(Line::from(" collecting...")),
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    /// nmon `G` view (nmon's `g` is taken here by the graphics toggle):
    /// per-group I/O aggregated from member disks, plus a totals line.
    /// Groups come from `-g <file>` or `-g auto` (one per disk).
    fn draw_dgroups(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" disk groups ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        let groups: Vec<disk::DiskGroup> = if !self.disk_groups.is_empty() {
            self.disk_groups.clone()
        } else if self.disk_groups_auto {
            disk::auto_groups(
                &s.disk
                    .iter()
                    .map(|d| d.name.clone())
                    .collect::<Vec<String>>(),
            )
        } else {
            vec![]
        };
        if groups.is_empty() {
            f.render_widget(
                Paragraph::new(
                    " no disk groups configured:\nstart mtmon with -g <file> or -g auto, then press G",
                ),
                inner,
            );
            return;
        }
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<12}{:>5}{:>8}{:>10}{:>10}{:>9}{:>8}{:>9}",
                "group",
                "disks",
                "avg busy",
                "read KB/s",
                "write KB/s",
                "MB/s",
                "xfers/s",
                "blk KB"
            ),
            DIM,
        ))];
        let mut tot_disks = 0usize;
        let mut tot_busy = 0.0;
        let mut tot_r = 0.0;
        let mut tot_w = 0.0;
        let mut tot_x = 0.0;
        for g in &groups {
            let members: Vec<&disk::DiskDev> = g
                .disks
                .iter()
                .filter_map(|n| s.disk.iter().find(|d| d.name == *n))
                .collect();
            // nmon divides by the declared member count, so absent disks
            // read as zero busy rather than inflating the average.
            // nz(): an empty f64 sum is -0.0 on current rustc, which would
            // print as "-0.0" for groups with no present members.
            let declared = g.disks.len().max(1);
            let busy = nz(members.iter().map(|d| d.busy_pct).sum::<f64>() / declared as f64);
            let r = nz(members.iter().map(|d| d.read_bps).sum::<f64>() / 1024.0);
            let w = nz(members.iter().map(|d| d.write_bps).sum::<f64>() / 1024.0);
            let x = nz(members.iter().map(|d| d.iops).sum::<f64>());
            let blk = if x > 0.0 && r + w > 0.0 {
                (r + w) / x
            } else {
                0.0
            };
            lines.push(Line::from(format!(
                "{:<12}{:>5}{:>7.1}%{:>10.1}{:>10.1}{:>9.2}{:>8.1}{:>9.1}",
                truncate(&g.name, 12),
                members.len(),
                busy,
                r,
                w,
                (r + w) / 1024.0,
                x,
                blk
            )));
            tot_disks += members.len();
            tot_busy += busy;
            tot_r += r;
            tot_w += w;
            tot_x += x;
        }
        // nmon's totals: mean of the per-group average busy.
        let avg = if groups.is_empty() {
            0.0
        } else {
            tot_busy / groups.len() as f64
        };
        lines.push(Line::from(Span::styled(
            format!(
                "GROUPS={} TOTALS disks={} avg busy {:.1}%  read {:.1}  write {:.1} KB/s  xfers {:.1}/s",
                groups.len(),
                tot_disks,
                avg,
                tot_r,
                tot_w,
                tot_x
            ),
            DIM,
        )));
        f.render_widget(Paragraph::new(lines), inner);
    }

    /// nmon `j` view: mounted filesystems with df-style usage. Mounts whose
    /// statfs fails (stale automount, dead NFS) keep "-" instead of bogus
    /// numbers; virtual filesystems are filtered in the collector.
    fn draw_fs(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let block = panel(" filesystems ", self.no_box);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = snap else {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        // Fixed prefix: device(20) + size/used/avail(6) + use%/inode(5) +
        // type(9) + separators; the mount point takes the rest.
        const PREFIX: usize = 64;
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "{:<20} {:>6} {:>6} {:>6} {:>5} {:>5} {:>9} {}",
                "Filesystem", "Size", "Used", "Avail", "Use%", "IUsed", "Type", "Mount point"
            ),
            DIM,
        ))];
        let mount_w = inner.width.saturating_sub(PREFIX as u16) as usize;
        for fs in &s.fs {
            let (size, used, avail, use_s, ino_s, use_style) = if fs.size_b == 0 {
                (
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    DIM,
                )
            } else {
                (
                    fmt_size(fs.size_b),
                    fmt_size(fs.used_b),
                    fmt_size(fs.avail_b),
                    format!("{:.0}%", fs.use_pct().ceil()),
                    match fs.inode_pct() {
                        Some(p) => format!("{:.0}%", p.ceil()),
                        None => "-".to_string(),
                    },
                    Style::new().fg(pct_color(fs.use_pct())),
                )
            };
            lines.push(Line::from(vec![
                Span::raw(format!("{:<20}", truncate(&fs.device, 20))),
                Span::raw(format!(" {size:>6} {used:>6} {avail:>6} ")),
                Span::styled(format!("{use_s:>5} {ino_s:>5} "), use_style),
                Span::raw(format!(
                    "{:>9} {}",
                    truncate(&fs.fstype, 9),
                    truncate(&fs.mount, mount_w)
                )),
            ]));
        }
        if inner.height > 0 && lines.len() > inner.height as usize {
            let extra = lines.len() - inner.height as usize;
            lines.truncate(inner.height as usize - 1);
            lines.push(Line::from(Span::styled(
                format!("... +{extra} more mounts"),
                DIM,
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_proc(&mut self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let Some(s) = snap else {
            let block = panel(" processes ", self.no_box);
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        let mut procs = s.procs.clone();
        if self.busy_only {
            // nmon hides processes below `ignore_procdisk_threshold` (0.1% CPU).
            procs.retain(|p| p.cpu_pct >= 0.1);
        }
        match self.sort_mode {
            ProcSort::Nice => procs.sort_by(|a, b| {
                a.nice
                    .cmp(&b.nice)
                    .then(a.priority.cmp(&b.priority))
                    .then(a.pid.cmp(&b.pid))
            }),
            ProcSort::Cpu => procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct)),
            ProcSort::Mem => procs.sort_by_key(|a| std::cmp::Reverse(a.rss_kb)),
            ProcSort::Io => procs.sort_by_key(|a| std::cmp::Reverse(a.io_bytes)),
        }

        // Block::inner is pure, so bounds are known before the titled block
        // is rendered (the title carries the scroll position).
        let inner = panel("", self.no_box).inner(area);
        let rows = inner.height.saturating_sub(1) as usize; // header row
        self.proc_rows = rows;
        let max_scroll = procs.len().saturating_sub(rows);
        // Clamp on every draw: the reserved panel height, a re-sort, the
        // `.` filter and a terminal resize can all leave the scroll past
        // the end of the list (issue #19).
        self.clamp_scroll(View::Proc, max_scroll);
        let scroll = self.proc_scroll();
        let title = if scroll > 0 {
            format!(
                " processes (by {}, {}-{}) ",
                self.sort_mode.label(),
                scroll + 1,
                (scroll + rows).min(procs.len())
            )
        } else {
            format!(" processes (by {}) ", self.sort_mode.label())
        };
        let block = panel(title, self.no_box);
        f.render_widget(block, area);

        let visible = &procs[scroll..];
        // Fixed columns before COMMAND; widths match the header formats below.
        const ARGS_PREFIX_W: usize = 23;
        const FULL_PREFIX_W: usize = 61;
        let (header, prefix) = if self.args_mode {
            // nmon args-only mode: PID, %CPU, resident size, full command.
            (
                format!("{:>7} {:>5} {:>8} {}", "PID", "CPU%", "MEM", "COMMAND"),
                ARGS_PREFIX_W,
            )
        } else {
            (
                format!(
                    "{:>7} {:<16} {:>3} {:>3} {:^2} {:>5} {:>8} {:>8} {}",
                    "PID", "NAME", "PRI", "NI", "ST", "CPU%", "MEM", "IO", "COMMAND"
                ),
                FULL_PREFIX_W,
            )
        };
        let cmd_w = inner.width.saturating_sub(prefix as u16) as usize;
        let mut lines = vec![Line::from(Span::styled(header, DIM))];
        for p in visible.iter().take(rows) {
            let row = if self.args_mode {
                format!(
                    "{:>7} {:>5.1} {:>8} {}",
                    p.pid,
                    p.cpu_pct,
                    fmt_kb(p.rss_kb),
                    truncate(&p.cmd, cmd_w),
                )
            } else {
                format!(
                    "{:>7} {:<16} {:>3} {:>3} {:^2} {:>5.1} {:>8} {:>8} {}",
                    p.pid,
                    truncate(&p.name, 16),
                    p.priority,
                    p.nice,
                    p.state,
                    p.cpu_pct,
                    fmt_kb(p.rss_kb),
                    fmt_bytes(p.io_bytes),
                    truncate(&p.cmd, cmd_w),
                )
            };
            lines.push(Line::from(row));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_kernel(&self, f: &mut Frame, area: Rect, snap: &Option<Snapshot>) {
        let [stats, ctxt, intr] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .areas(area);

        let block = panel(" kernel ", self.no_box);
        let inner = block.inner(stats);
        f.render_widget(block, stats);
        let Some(s) = snap else {
            f.render_widget(Paragraph::new(" collecting..."), inner);
            return;
        };
        let k = &s.kernel;
        let lines = vec![
            kv("Run queue", &k.procs_running.to_string()),
            kv("Blocked", &k.procs_blocked.to_string()),
            Line::from(""),
            kv("Context switch", &format!("{:.0} /s", k.ctxt_per_sec)),
            kv("Interrupts", &format!("{:.0} /s", k.intr_per_sec)),
            kv("Forks", &format!("{:.1} /s", k.forks_per_sec)),
            Line::from(""),
            kv(
                "Load avg",
                &format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]),
            ),
            kv("Uptime", &fmt_dur(s.uptime_secs)),
            Line::from(""),
            // fmt_rate is bytes-based; vmstat pgpgin/pgpgout rates are KB/s.
            kv("Page in", &fmt_rate(k.pgpgin_per_sec * 1024.0)),
            kv("Page out", &fmt_rate(k.pgpgout_per_sec * 1024.0)),
            kv("Maj faults", &format!("{:.1} /s", k.pgmajfault_per_sec)),
        ];
        f.render_widget(Paragraph::new(lines), inner);

        for (area, hist, title) in [
            (ctxt, &self.hist_ctxt, " context switches "),
            (intr, &self.hist_intr, " interrupts "),
        ] {
            let block = panel(title, self.no_box);
            let inner = block.inner(area);
            f.render_widget(block, area);
            let data: Vec<u64> = hist.iter().copied().collect();
            f.render_widget(Sparkline::default().data(data), inner);
        }
    }
}

fn kv(label: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<13}"), LABEL),
        Span::raw(value.to_string()),
    ])
}

fn pct_color(p: f64) -> Color {
    if p < 60.0 {
        Color::Green
    } else if p < 85.0 {
        Color::Yellow
    } else {
        Color::Red
    }
}

/// Normalize negative zero so it never prints as "-0.0".
fn nz(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// Fill `width` cells proportional to `pct` (0-100): █ filled, ░ empty.
fn pct_bar(pct: f64, width: usize) -> String {
    let n = ((pct.clamp(0.0, 100.0) / 100.0) * width as f64) as usize;
    "█".repeat(n) + &"░".repeat(width.saturating_sub(n))
}

/// One cell of a wide-view column: 5 chars wide with the bar character
/// centred. `r` counts up from the bottom row, so the bar fills upwards.
fn wide_cell(pct: f64, h: usize, r: usize) -> String {
    let p = pct.clamp(0.0, 100.0);
    let full = (p / 100.0 * h as f64) as usize;
    let ch = if r < full {
        '#'
    } else if r == full && p > 0.0 && full < h {
        // partially filled bottom cell
        '.'
    } else {
        ' '
    };
    format!(" {ch}  ")
}

/// Stacked bar of the whole machine split by state, in nmon's `c` order.
/// guest/guest_nice are omitted: the kernel already counts them in `user`.
fn cpu_stacked_bar(p: &cpu::Parts, width: usize) -> Line<'static> {
    if width == 0 {
        return Line::from("");
    }
    let segs = [
        (p.user, Color::Blue),
        (p.nice, Color::Cyan),
        (p.system, Color::Red),
        (p.irq, Color::Yellow),
        (p.softirq, Color::LightYellow),
        (p.iowait, Color::Magenta),
        (p.steal, Color::LightRed),
        (p.idle, Color::DarkGray),
    ];
    let sum: f64 = segs.iter().map(|(v, _)| nz(*v)).sum::<f64>();
    if sum <= 0.0 {
        return Line::from(Span::styled("░".repeat(width), DIM));
    }
    let mut spans: Vec<Span> = Vec::new();
    let mut used = 0usize;
    for (i, (v, color)) in segs.iter().enumerate() {
        // the last segment soaks up rounding slack so the bar always fills
        let n = if i + 1 == segs.len() {
            width - used
        } else {
            (nz(*v) / sum * width as f64).round() as usize
        };
        let n = n.min(width - used);
        if n == 0 {
            continue;
        }
        used += n;
        spans.push(Span::styled("█".repeat(n), Style::new().fg(*color)));
    }
    Line::from(spans)
}

/// Numbers behind the stacked bar, with steal and guest called out.
fn cpu_parts_line(p: &cpu::Parts) -> Line<'static> {
    let num = |v: f64| format!("{:>5.1}  ", nz(v));
    Line::from(vec![
        Span::styled("user ", DIM),
        Span::raw(num(p.user)),
        Span::styled("nice ", DIM),
        Span::raw(num(p.nice)),
        Span::styled("sys ", DIM),
        Span::raw(num(p.system)),
        Span::styled("irq ", DIM),
        Span::styled(num(p.irq), Style::new().fg(Color::Yellow)),
        Span::styled("sirq ", DIM),
        Span::styled(num(p.softirq), Style::new().fg(Color::LightYellow)),
        Span::styled("iowait ", DIM),
        Span::styled(num(p.iowait), Style::new().fg(Color::Magenta)),
        Span::styled("steal ", DIM),
        Span::styled(
            num(p.steal),
            Style::new().fg(if p.steal > 0.5 {
                Color::LightRed
            } else {
                Color::Reset
            }),
        ),
        Span::styled("guest ", DIM),
        Span::raw(num(p.guest)),
        Span::styled("gnice ", DIM),
        Span::raw(num(p.guest_nice)),
        Span::styled("idle ", DIM),
        Span::raw(format!("{:>5.1}", nz(p.idle))),
    ])
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

fn fmt_kb(kb: u64) -> String {
    if kb < 1024 {
        format!("{kb} KB")
    } else if kb < 1024 * 1024 {
        format!("{:.1} MB", kb as f64 / 1024.0)
    } else if kb < 1024 * 1024 * 1024 {
        format!("{:.2} GB", kb as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} TB", kb as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn fmt_bytes(b: u64) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.0} KB", b as f64 / 1024.0)
    } else if b < 1024 * 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", b as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

/// df-style human size for the filesystem table: "466G", "1.2T", "932M".
fn fmt_size(b: u64) -> String {
    const UNITS: [char; 6] = ['B', 'K', 'M', 'G', 'T', 'P'];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b}B")
    } else if v >= 100.0 || v.fract() == 0.0 {
        format!("{v:.0}{}", UNITS[u])
    } else {
        format!("{v:.1}{}", UNITS[u])
    }
}

fn fmt_rate(bps: f64) -> String {
    if bps < 1024.0 {
        format!("{bps:.0} B/s")
    } else if bps < 1024.0 * 1024.0 {
        format!("{:.1} KB/s", bps / 1024.0)
    } else if bps < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB/s", bps / (1024.0 * 1024.0 * 1024.0))
    }
}

fn fmt_dur(secs: f64) -> String {
    let s = secs as u64;
    let (d, h, m) = (s / 86400, (s % 86400) / 3600, (s % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// Panel frame for every section. With `no_box` (nmon `B`) the surrounding
/// border collapses to a single rule carrying the title — what nmon draws when
/// its box option is off — and the inner area loses exactly that one row.
fn panel<T>(title: T, no_box: bool) -> Block<'static>
where
    T: Into<Line<'static>>,
{
    let block = if no_box {
        Block::new().borders(Borders::TOP)
    } else {
        Block::bordered()
    };
    block.title(title)
}

/// `b` — monochrome. Walk the finished buffer and clear every foreground and
/// background colour, leaving the bold/dim modifiers alone so the hierarchy
/// built from them still reads. Stripping here rather than at each of the ~65
/// styled call sites also keeps 24-bit colour sequences off slow SSH links.
fn strip_colors(f: &mut Frame) {
    let buf = f.buffer_mut();
    let area = *buf.area();
    strip_cells(buf, area);
}

fn strip_cells(buf: &mut Buffer, area: Rect) {
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.fg = Color::Reset;
                cell.bg = Color::Reset;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_cells_clears_colours_but_keeps_attributes() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        buf[(0, 0)].fg = Color::Red;
        buf[(0, 0)].bg = Color::Blue;
        buf[(0, 0)].modifier = Modifier::BOLD;
        buf[(3, 1)].fg = Color::Cyan;
        let area = *buf.area();
        strip_cells(&mut buf, area);
        let c = &buf[(0, 0)];
        assert_eq!(c.fg, Color::Reset);
        assert_eq!(c.bg, Color::Reset);
        assert!(c.modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(3, 1)].fg, Color::Reset);
    }

    /// `B` collapses the frame to a single ruled title row: the content loses
    /// exactly one row and keeps the full width, the way nmon draws it.
    #[test]
    fn panel_no_box_loses_one_row_and_keeps_width() {
        let area = Rect::new(0, 0, 20, 6);
        let boxed = panel(" x ", false).inner(area);
        let flat = panel(" x ", true).inner(area);
        assert_eq!(boxed.width, area.width - 2);
        assert_eq!(boxed.height, area.height - 2);
        assert_eq!(flat.width, area.width);
        assert_eq!(flat.height, area.height - 1);
    }

    /// A core going online or offline changes the length of the per-core
    /// sample between frames. The averages must resize rather than panic or
    /// silently pair the wrong core with the wrong slot.
    #[test]
    fn long_avg_resizes_when_the_core_count_changes() {
        let mut avg = LongAvg::default();
        avg.update(1.0, 50.0, &[10.0, 20.0, 30.0]);
        assert_eq!(avg.per_core.len(), 3);
        assert_eq!(avg.total, [50.0; 3]);

        // A core drops out: the slot count follows the new sample and the
        // surviving slots are re-seeded from the new sample rather than eased
        // up from zero. Each slot holds its own core's value, not the total.
        avg.update(1.0, 40.0, &[10.0, 20.0]);
        assert_eq!(avg.per_core.len(), 2);
        assert_eq!(avg.per_core[0], [10.0; 3]);
        assert_eq!(avg.per_core[1], [20.0; 3]);
        assert_eq!(avg.total, [40.0; 3]);

        // Growing again behaves the same way.
        avg.update(1.0, 100.0, &[10.0, 20.0, 30.0, 40.0]);
        assert_eq!(avg.per_core.len(), 4);
        assert_eq!(avg.per_core[3], [40.0; 3]);
    }

    /// The first snapshot after startup has no previous counters, so every
    /// reading is zero. Seeding the averages from it would pin them near
    /// zero for a quarter of an hour.
    #[test]
    fn long_avg_ignores_the_degenerate_first_sample() {
        let mut avg = LongAvg::default();
        avg.update(1.0, 0.0, &[0.0, 0.0]);
        assert!(avg.per_core.is_empty());
        assert_eq!(avg.total, [0.0; 3]);

        // A real sample now seeds instead of easing up.
        avg.update(1.0, 25.0, &[25.0, 25.0]);
        assert_eq!(avg.per_core.len(), 2);
        assert_eq!(avg.per_core[0], [25.0; 3]);
    }

    /// `--view` accepts panel names, aliases, and any case/spacing.
    #[test]
    fn view_from_name_accepts_names_and_aliases() {
        assert_eq!(View::from_name("cpu"), Some(View::Cpu));
        assert_eq!(View::from_name("CPU"), Some(View::Cpu));
        assert_eq!(View::from_name("Memory"), Some(View::Mem));
        assert_eq!(View::from_name("mem"), Some(View::Mem));
        assert_eq!(View::from_name("mhz"), Some(View::Mhz));
        assert_eq!(View::from_name("net"), Some(View::Net));
        assert_eq!(View::from_name("network"), Some(View::Net));
        assert_eq!(View::from_name("nfs"), Some(View::Nfs));
        assert_eq!(View::from_name("disks"), Some(View::Disk));
        assert_eq!(View::from_name("disk map"), Some(View::Diskmap));
        assert_eq!(View::from_name("disk-map"), Some(View::Diskmap));
        assert_eq!(View::from_name("disk groups"), Some(View::DiskGroups));
        assert_eq!(View::from_name("groups"), Some(View::DiskGroups));
        assert_eq!(View::from_name("fs"), Some(View::Filesystem));
        assert_eq!(View::from_name("filesystems"), Some(View::Filesystem));
        assert_eq!(View::from_name("proc"), Some(View::Proc));
        assert_eq!(View::from_name("processes"), Some(View::Proc));
        assert_eq!(View::from_name("kernel"), Some(View::Kernel));
        assert_eq!(View::from_name("bogus"), None);
        assert_eq!(View::from_name(""), None);
    }

    /// Cycling walks every view in `ALL` order and wraps back to the first.
    #[test]
    fn view_next_walks_all_views_and_wraps() {
        let mut v = View::Cpu;
        for &expected in View::ALL.iter() {
            assert_eq!(v, expected);
            v = v.next();
        }
        assert_eq!(v, View::Cpu);
    }

    /// The stack keeps at least one panel: toggling adds in stack order,
    /// removing frees the panel, and toggling the only panel shown is a
    /// no-op rather than a blank screen.
    #[test]
    fn panel_stack_toggle_solo_and_minimum() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        assert_eq!(ui.views(), vec![View::Cpu]);

        ui.toggle_panel(View::Mem);
        assert_eq!(ui.views(), vec![View::Cpu, View::Mem]);
        ui.toggle_panel(View::Cpu);
        assert_eq!(ui.views(), vec![View::Mem]);

        // The last panel cannot be toggled off.
        ui.toggle_panel(View::Mem);
        assert_eq!(ui.views(), vec![View::Mem]);

        ui.solo(View::Kernel);
        assert_eq!(ui.views(), vec![View::Kernel]);
        assert!(ui.has(View::Kernel));
        assert!(!ui.has(View::Cpu));
    }

    /// Panel heights are fixed reservations (issue #19): they default to the
    /// view's measured rows and survive toggles and soloes unchanged, so no
    /// refresh can reflow the stack.
    #[test]
    fn panel_heights_are_fixed_reservations() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        assert_eq!(ui.panel(View::Cpu).unwrap().height, View::Cpu.rows());
        assert_eq!(ui.panel(View::Mem).unwrap().height, View::Mem.rows());

        // Removing a panel leaves the survivor's height alone.
        ui.toggle_panel(View::Cpu);
        assert_eq!(ui.views(), vec![View::Mem]);
        assert_eq!(ui.panel(View::Mem).unwrap().height, View::Mem.rows());

        // A panel already in the stack keeps its window when soloed...
        ui.toggle_panel(View::Kernel);
        ui.solo(View::Kernel);
        assert_eq!(ui.views(), vec![View::Kernel]);
        assert_eq!(ui.panel(View::Kernel).unwrap().height, View::Kernel.rows());

        // ...and a fresh panel starts at its measured default.
        ui.solo(View::Cpu);
        assert_eq!(ui.panel(View::Cpu).unwrap().height, View::Cpu.rows());
    }

    /// The issue #20 audit's default reservations, verbatim. This table is the
    /// contract documented on [`View::rows`]; change a default and you must
    /// update both it and this test together.
    #[test]
    fn default_panel_heights_match_audit() {
        let expected = [
            (View::Cpu, 12),
            (View::Mem, 18),
            (View::Mhz, 6),
            (View::Net, 21),
            (View::Nfs, 8),
            (View::Disk, 10),
            (View::Diskmap, 5),
            (View::DiskGroups, 6),
            (View::Filesystem, 8),
            (View::Proc, 10),
            (View::Kernel, 10),
        ];
        for (view, rows) in expected {
            assert_eq!(
                view.rows(),
                rows,
                "{:?} default height drifted from the #20 audit",
                view
            );
        }
    }

    /// No panel reserves fewer rows than a title + one content row + border
    /// (4), nor more than a large slice of a full screen (36); a stack of the
    /// reserved heights has to fit a typical window.
    #[test]
    fn default_panel_heights_are_sane() {
        for view in View::ALL {
            let r = view.rows();
            assert!(r >= 4, "{:?} reserves too few rows ({r})", view);
            assert!(r <= 36, "{:?} reserves too many rows ({r})", view);
        }
    }

    /// A resize re-clips the stack: clipped panels come back as rows become
    /// available, at their reserved height and in stack order. Surviving
    /// panels never change height — nothing is proportionally reflowed.
    #[test]
    fn resize_recips_stack_without_reflow() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem); // Cpu 12 + Mem 18 = 30 reserved rows
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();

        // The content area is 14 rows: the cpu panel's 12 fit, the memory
        // panel's 18 do not, so memory is clipped off the bottom.
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.panel(View::Cpu).unwrap().rect.height, View::Cpu.rows());
        assert_eq!(ui.panel(View::Mem).unwrap().rect.height, 0);

        // Growing the terminal brings memory back at its reserved height,
        // below the cpu panel and unchanged by the resize.
        term.backend_mut().resize(80, 40);
        term.draw(|f| ui.draw(f, &None)).unwrap();
        let cpu = ui.panel(View::Cpu).unwrap().rect;
        let mem = ui.panel(View::Mem).unwrap().rect;
        assert_eq!(cpu.height, View::Cpu.rows());
        assert_eq!(mem.height, View::Mem.rows());
        assert_eq!(mem.y, cpu.y + cpu.height);

        // Shrinking clips again; the stack order and reserved heights hold.
        term.backend_mut().resize(80, 16);
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.panel(View::Mem).unwrap().rect.height, 0);
        assert_eq!(ui.panel(View::Cpu).unwrap().height, View::Cpu.rows());
    }

    /// Scroll positions live on the panel and are clamped against the
    /// content whenever it shrinks (resize, sort, filter), never past the
    /// end of the list.
    #[test]
    fn proc_scroll_clamps_to_content() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.solo(View::Proc);
        ui.set_proc_scroll(usize::MAX);
        ui.clamp_scroll(View::Proc, 4);
        assert_eq!(ui.proc_scroll(), 4);

        // Clamping is a no-op while the content still fits below.
        ui.clamp_scroll(View::Proc, 10);
        assert_eq!(ui.proc_scroll(), 4);

        // Scrolling past a list that grew is allowed...
        ui.set_proc_scroll(50);
        ui.clamp_scroll(View::Proc, 100);
        assert_eq!(ui.proc_scroll(), 50);

        // ...and the proc panel missing from the stack is a no-op.
        ui.solo(View::Cpu);
        ui.set_proc_scroll(9);
        assert_eq!(ui.proc_scroll(), 0);
    }

    /// Every panel reserves a positive fixed height, so the stack layout
    /// never renders a zero-row panel.
    #[test]
    fn every_view_has_a_stack_height() {
        for v in View::ALL {
            assert!(v.rows() >= 4, "{v:?} has rows() == {}", v.rows());
        }
    }

    fn mouse_event(kind: MouseEventKind, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column: 5,
            row,
            modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
        }
    }

    /// Issue #22: boundary hit-testing, the drag-resize with its clamps, the
    /// hover highlight state, and drag teardown.
    #[test]
    fn mouse_drag_resizes_panel_boundary() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem); // Cpu 12 + Mem 18 = 30 reserved rows
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();

        // The boundary is the memory panel's title row: header (1) + cpu (12).
        let boundary = 1 + View::Cpu.rows();
        assert_eq!(ui.boundary_at(boundary), Some(0));
        assert_eq!(ui.boundary_at(boundary - 1), None);
        assert_eq!(ui.boundary_at(boundary + 1), None);

        // Hover highlights the boundary; moving off clears it, and a repeat
        // event with no state change repaints nothing.
        assert!(ui.mouse(mouse_event(MouseEventKind::Moved, boundary)));
        assert_eq!(ui.hover, Some(0));
        assert!(ui.mouse(mouse_event(MouseEventKind::Moved, boundary + 3)));
        assert_eq!(ui.hover, None);
        assert!(!ui.mouse(mouse_event(MouseEventKind::Moved, boundary + 3)));

        // Press on the boundary starts the drag...
        assert!(ui.mouse(mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            boundary
        )));
        assert!(ui.drag.is_some());

        // ...dragging down 4 rows grows cpu to 16 and shrinks memory to 14,
        // and the next draw places them accordingly.
        assert!(ui.mouse(mouse_event(
            MouseEventKind::Drag(MouseButton::Left),
            boundary + 4
        )));
        assert_eq!(ui.panel(View::Cpu).unwrap().height, 16);
        assert_eq!(ui.panel(View::Mem).unwrap().height, 14);
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.panel(View::Mem).unwrap().rect.y, 1 + 16);

        // Dragging back up past the minimum clamps: cpu stops at the minimum
        // and memory keeps the difference — the pair always sums to 30.
        assert!(ui.mouse(mouse_event(MouseEventKind::Drag(MouseButton::Left), 0)));
        assert_eq!(ui.panel(View::Cpu).unwrap().height, MIN_PANEL_H);
        assert_eq!(ui.panel(View::Mem).unwrap().height, 30 - MIN_PANEL_H);

        // Release ends the drag; further drag events are inert.
        assert!(ui.mouse(mouse_event(MouseEventKind::Up(MouseButton::Left), 0)));
        assert!(ui.drag.is_none());
        assert!(!ui.mouse(mouse_event(
            MouseEventKind::Drag(MouseButton::Left),
            boundary + 4
        )));
        assert_eq!(ui.panel(View::Cpu).unwrap().height, MIN_PANEL_H);
    }

    /// Boundaries exist only between two visible panels: a lone panel takes
    /// the whole content area and has none, and a panel clipped off the
    /// bottom of the stack cannot be resized against.
    #[test]
    fn no_boundary_without_two_visible_panels() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.boundary_at(1), None); // lone panel, no boundary

        ui.toggle_panel(View::Mem);
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.boundary_at(1 + View::Cpu.rows()), Some(0));

        // Shrink below the stack: memory clips away and its boundary with it.
        term.backend_mut().resize(80, 16);
        term.draw(|f| ui.draw(f, &None)).unwrap();
        assert_eq!(ui.panel(View::Mem).unwrap().rect.height, 0);
        assert_eq!(ui.boundary_at(1 + View::Cpu.rows()), None);
    }

    /// Issue #23: the selection ring walks the stack with Tab / Shift+Tab and
    /// wraps around in both directions.
    #[test]
    fn select_next_and_prev_cycle_the_selection() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        ui.toggle_panel(View::Mhz);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();

        assert_eq!(ui.active, None);
        assert!(ui.select_next());
        assert_eq!(ui.active, Some(View::Cpu));
        assert!(ui.select_next());
        assert_eq!(ui.active, Some(View::Mem));
        assert!(ui.select_next());
        assert_eq!(ui.active, Some(View::Mhz));
        assert!(ui.select_next()); // wraps to the first
        assert_eq!(ui.active, Some(View::Cpu));
        assert!(ui.select_prev()); // wraps back to the last
        assert_eq!(ui.active, Some(View::Mhz));
    }

    /// Issue #23: `[` / `]` move the selected panel one slot; the edges and a
    /// missing selection are no-ops, and a stale selection self-clears.
    #[test]
    fn move_active_reorders_the_stack() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        ui.toggle_panel(View::Mhz);
        assert_eq!(ui.views(), vec![View::Cpu, View::Mem, View::Mhz]);

        ui.active = Some(View::Mhz);
        assert!(ui.move_active(true));
        assert_eq!(ui.views(), vec![View::Cpu, View::Mhz, View::Mem]);
        assert!(ui.move_active(false));
        assert_eq!(ui.views(), vec![View::Cpu, View::Mem, View::Mhz]);

        // Edges refuse to move.
        ui.active = Some(View::Cpu);
        assert!(!ui.move_active(true));
        ui.active = Some(View::Mhz);
        assert!(!ui.move_active(false));
        assert_eq!(ui.views(), vec![View::Cpu, View::Mem, View::Mhz]);

        // No selection is a no-op; a selection whose panel was toggled off
        // self-clears instead of moving.
        ui.active = None;
        assert!(!ui.move_active(true));
        ui.active = Some(View::Kernel);
        assert!(!ui.move_active(true));
        assert_eq!(ui.active, None);
    }

    /// Issue #23: pressing inside a panel body and dragging over another panel
    /// reorders the stack on release. The preview tracks the drop target, the
    /// dragged panel is identified by view across the move, and a press on a
    /// boundary row still resizes instead of reordering.
    #[test]
    fn mouse_reorders_panel_by_body_drag() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        ui.toggle_panel(View::Mhz);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();

        // Cpu rows 1..12 (title 1), Mem 13..30 (title 13), Mhz 31..36
        // (title 31). Row 13 is the cpu/memory boundary: a press there must
        // resize, not reorder.
        let boundary = 1 + View::Cpu.rows();
        assert!(ui.mouse(mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            boundary
        )));
        assert!(ui.drag.is_some());
        assert!(ui.reorder.is_none());
        assert!(ui.mouse(mouse_event(MouseEventKind::Up(MouseButton::Left), 0)));
        assert!(ui.drag.is_none());

        // Press inside the cpu body and drag over the mhz panel.
        assert!(ui.mouse(mouse_event(MouseEventKind::Down(MouseButton::Left), 5)));
        assert!(ui.reorder.is_some());
        assert_eq!(ui.reorder.as_ref().unwrap().view, View::Cpu);

        assert!(ui.mouse(mouse_event(MouseEventKind::Drag(MouseButton::Left), 31 + 2)));
        assert_eq!(ui.reorder.as_ref().unwrap().preview, Some(2));
        term.draw(|f| ui.draw(f, &None)).unwrap(); // render the drop preview

        // Release drops cpu at mhz's index: [Mem, Mhz, Cpu].
        assert!(ui.mouse(mouse_event(MouseEventKind::Up(MouseButton::Left), 31 + 2)));
        assert!(ui.reorder.is_none());
        assert_eq!(ui.views(), vec![View::Mem, View::Mhz, View::Cpu]);
    }

    /// Issue #21: `|` cycles the requested column count 1 -> 2 -> 3 -> 1, and
    /// the selected panel walks between them with Ctrl+Left/Right. Both clamp
    /// at the edges instead of pushing a panel off the stack.
    #[test]
    fn columns_cycle_and_panels_move_between_them() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        assert_eq!(ui.columns, 1);
        // No selection: nothing to move.
        assert!(!ui.move_active_column(true));
        assert!(!ui.move_active_column(false));

        assert!(ui.cycle_columns());
        assert_eq!(ui.columns, 2);
        assert!(ui.cycle_columns());
        assert_eq!(ui.columns, MAX_COLUMNS);
        assert!(ui.cycle_columns());
        assert_eq!(ui.columns, 1);

        ui.toggle_panel(View::Mem);
        ui.columns = 3;
        assert!(ui.select_next());
        assert_eq!(ui.active, Some(View::Cpu));

        assert!(ui.move_active_column(true));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 1);
        assert!(ui.move_active_column(true));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 2);
        // At the right edge of the requested columns: a no-op.
        assert!(!ui.move_active_column(true));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 2);
        assert!(ui.move_active_column(false));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 1);
        assert!(ui.move_active_column(false));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 0);
        assert!(!ui.move_active_column(false));
        assert_eq!(ui.panel(View::Cpu).unwrap().column, 0);
    }

    /// A panel toggled off while selected leaves `active` pointing at a view
    /// that is gone; moving it between columns clears the stale selection
    /// instead of acting on nothing.
    #[test]
    fn move_active_column_clears_a_stale_selection() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        ui.columns = 2;
        ui.select_next();
        assert_eq!(ui.active, Some(View::Cpu));
        // toggle_panel never touches `active`, so the selection goes stale.
        ui.toggle_panel(View::Cpu);
        assert!(!ui.has(View::Cpu));
        assert_eq!(ui.active, Some(View::Cpu));
        assert!(!ui.move_active_column(true));
        assert_eq!(ui.active, None);
    }

    /// Issue #21: the effective column count is the requested count clamped by
    /// the panel count (no column is ever left empty) and by the terminal
    /// width (no column narrower than [`MIN_COL_W`]).
    #[test]
    fn effective_columns_clamps_by_panels_and_width() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.columns = MAX_COLUMNS;
        // One panel: never more than one column.
        assert_eq!(ui.effective_columns(300), 1);
        ui.toggle_panel(View::Mem);
        // Two panels: at most two columns, whatever is requested.
        assert_eq!(ui.effective_columns(300), 2);
        // Width caps it: 120 columns fits two, 119 fits one.
        assert_eq!(ui.effective_columns(MIN_COL_W * 2), 2);
        assert_eq!(ui.effective_columns(MIN_COL_W * 2 - 1), 1);
        assert_eq!(ui.effective_columns(0), 1);
        // A single column is always at least one, even on a tiny terminal.
        ui.columns = 1;
        assert_eq!(ui.effective_columns(10), 1);
    }

    /// Issue #21: with two columns requested on a wide terminal the stack
    /// splits into equal-width columns, each stacking its own panels, and the
    /// last column absorbs the rounding remainder.
    #[test]
    fn two_columns_split_the_width() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        // `|` splits the two panels one per column.
        assert!(ui.cycle_columns());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(121, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();

        // 121 / 2 = 60 each; the second column takes the extra column.
        assert_eq!(
            ui.panel(View::Cpu).unwrap().rect,
            Rect::new(0, 1, 60, View::Cpu.rows())
        );
        assert_eq!(
            ui.panel(View::Mem).unwrap().rect,
            Rect::new(60, 1, 61, View::Mem.rows())
        );
    }

    /// Issue #21: a panel parked past the last rendered column stacks into it
    /// instead of vanishing, so moving a panel on a wide terminal and then
    /// narrowing the screen still shows every panel.
    #[test]
    fn panel_past_the_last_column_stacks_into_it() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        ui.toggle_panel(View::Mhz);
        ui.columns = 1;
        // Park the last panel two columns over, as a move made on a wider
        // terminal would have left it.
        ui.panel_mut(View::Mhz).unwrap().column = 2;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
        term.draw(|f| ui.draw(f, &None)).unwrap();

        // One column: every panel is full width and still stacks in order.
        let mhz = ui.panel(View::Mhz).unwrap();
        assert_eq!(mhz.rect.x, 0);
        assert_eq!(mhz.rect.width, 200);
        assert_eq!(mhz.rect.y, 1 + View::Cpu.rows() + View::Mem.rows());
    }

    /// Issue #21: the pixel-graph overlay anchors to wherever the CPU panel
    /// landed, so moving the panel into another column keeps the graphics in
    /// sync instead of stranding them on the old rect.
    #[test]
    fn graph_overlay_follows_the_cpu_panel_into_a_column() {
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.toggle_panel(View::Mem);
        // Two columns: cpu left, memory right.
        assert!(ui.cycle_columns());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 60)).unwrap();

        term.draw(|f| ui.draw(f, &None)).unwrap();
        let cpu = ui.panel(View::Cpu).unwrap().rect;
        assert_eq!(cpu.x, 0);
        assert_eq!(ui.graph_rect.x, cpu.x + 1);
        assert_eq!(ui.graph_rect.width, cpu.width - 2);
        let old_x = ui.graph_rect.x;

        // Move the CPU panel into the right-hand column and redraw.
        ui.select_next();
        assert_eq!(ui.active, Some(View::Cpu));
        assert!(ui.move_active_column(true));
        term.draw(|f| ui.draw(f, &None)).unwrap();

        let cpu = ui.panel(View::Cpu).unwrap().rect;
        assert_eq!(cpu.x, 60);
        // The anchor moved with the panel instead of stranding on the old x.
        assert_eq!(ui.graph_rect.x, cpu.x + 1);
        assert_eq!(ui.graph_rect.width, cpu.width - 2);
        assert_ne!(ui.graph_rect.x, old_x);
    }

    /// The help modal must be opaque. ratatui does not clear cells between
    /// widgets, so an unpainted modal interior lets the panel behind bleed
    /// through every gap between help lines. The cpu panel's core bars are the
    /// densest fill in the app, which makes them the worst case.
    #[test]
    fn help_modal_is_opaque_over_the_cpu_panel() {
        // A snapshot with sixteen busy cores so the cpu panel paints a wall of
        // green bars across the rows the modal covers.
        let snap = Some(Snapshot {
            cpu: cpu::CpuSample {
                per_core: vec![10.0; 16],
                ..Default::default()
            },
            mem: Default::default(),
            vmstat: Default::default(),
            freqs: vec![],
            net: vec![],
            disk: vec![],
            fs: vec![],
            procs: vec![],
            uptime_secs: 0.0,
            load: [0.0; 3],
            kernel: Default::default(),
            nfs: Default::default(),
            tcpudp: Default::default(),
            sockstat: Default::default(),
        });
        let mut ui = Ui::new(Arc::new(AtomicU64::new(1000)));
        ui.solo(View::Cpu);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 60)).unwrap();

        let green_count = |t: &ratatui::Terminal<ratatui::backend::TestBackend>| {
            let buf = t.backend().buffer();
            let area = *buf.area();
            (0..area.height)
                .flat_map(|y| (0..area.width).map(move |x| (x, y)))
                .filter(|&(x, y)| buf[(x, y)].fg == Color::Green)
                .count()
        };

        // Baseline: the core bars are there to bleed through.
        term.draw(|f| ui.draw(f, &snap)).unwrap();
        assert!(green_count(&term) > 0, "expected green core bars");

        // Open help and redraw over the same panel.
        ui.show_help = true;
        term.draw(|f| ui.draw(f, &snap)).unwrap();
        let buf = term.backend().buffer().clone();
        let area = *buf.area();

        // Locate the modal by its title, then walk outwards along the title
        // row to its corner glyphs. Taking the first and last `┌`/`┐` on the
        // row is not enough: another bordered panel can share the title row
        // — the cpu panel's "cores" block does at this terminal size — and
        // its corners would be read as the modal's, widening the checked
        // interior over bars the modal never covered.
        let needle = "mtmon help";
        let at = |x: u16, y: u16| {
            needle
                .chars()
                .enumerate()
                .all(|(i, c)| buf[(x + i as u16, y)].symbol() == c.to_string())
        };
        let (title_y, title_x) = (0..area.height)
            .find_map(|y| {
                (0..area.width.saturating_sub(needle.len() as u16))
                    .find(|&x| at(x, y))
                    .map(|x| (y, x))
            })
            .expect("help title position");
        // The title sits inside the top border, so only spaces and the corner
        // itself separate it from the left edge; a border sharing the row
        // (`─`) stops the scan before it runs away.
        let left = (0..title_x)
            .rev()
            .take_while(|&x| matches!(buf[(x, title_y)].symbol(), " " | "┌"))
            .last()
            .expect("modal left border");
        let right = (title_x + needle.len() as u16..area.width)
            .find(|&x| buf[(x, title_y)].symbol() == "┐")
            .expect("modal right border");

        // Nothing inside the modal may keep the cpu panel's green fill.
        let mut bleed = 0;
        for y in (title_y + 1)..(title_y + 1 + ui.help_rows as u16) {
            for x in (left + 1)..right {
                if buf[(x, y)].fg == Color::Green {
                    bleed += 1;
                }
            }
        }
        assert_eq!(
            bleed, 0,
            "{bleed} cells of the panel behind bled through the help modal"
        );

        // The bars are still present outside the modal, so the test is not
        // passing merely because the panel stopped drawing.
        assert!(
            green_count(&term) > 0,
            "core bars vanished outside the modal"
        );
    }
}
