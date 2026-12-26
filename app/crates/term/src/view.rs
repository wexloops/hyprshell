//! Main terminal view component for GPUI.
//!
//! This module provides [`TerminalView`], the primary component for embedding terminals
//! in GPUI applications. It manages:
//!
//! - **I/O Streams**: Accepts arbitrary [`Read`]/[`Write`]
//!   streams, allowing integration with any PTY implementation
//! - **Event Handling**: Keyboard and mouse input, with configurable callbacks
//! - **Rendering**: Efficient canvas-based rendering via [`TerminalRenderer`]
//! - **Configuration**: Font, colors, dimensions, and padding via [`TerminalConfig`]
//!
//! # Architecture
//!
//! The terminal uses a push-based async I/O architecture:
//!
//! 1. A background thread reads bytes from the PTY stdout in 4KB chunks
//! 2. Bytes are sent through a [flume](https://docs.rs/flume) channel to an async task
//! 3. The async task processes bytes through the VTE parser and calls `cx.notify()`
//! 4. GPUI repaints the terminal with the updated grid
//!
//! This approach ensures the terminal only wakes when data arrives, avoiding polling.
//!
//! # Thread Safety
//!
//! - [`TerminalView`] itself is not `Send` (it contains GPUI handles)
//! - The stdin writer is wrapped in `Arc<parking_lot::Mutex<>>` for thread-safe writes
//! - Callbacks ([`ResizeCallback`], [`KeyHandler`]) must be `Send + Sync`
//!
//! # Example
//!
//! ```ignore
//! use gpui::{Context, Edges, px};
//! use gpui_terminal::{ColorPalette, TerminalConfig, TerminalView};
//!
//! // In a GPUI window context:
//! let terminal = cx.new(|cx| {
//!     TerminalView::new(pty_writer, pty_reader, TerminalConfig::default(), cx)
//!         .with_resize_callback(move |cols, rows| {
//!             // Notify PTY of new dimensions
//!         })
//!         .with_exit_callback(|_, cx| {
//!             cx.quit();
//!         })
//! });
//!
//! // Focus the terminal to receive keyboard input
//! terminal.read(cx).focus_handle().focus(window);
//! ```

use alacritty_terminal::grid::Scroll;
use crate::colors::ColorPalette;
use crate::event::{GpuiEventProxy, TerminalEvent};
use crate::input::keystroke_to_bytes;
use crate::render::TerminalRenderer;
use crate::terminal::TerminalState;
use gpui::{Edges, *};
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

/// Configuration for terminal creation and runtime updates.
///
/// This struct defines the terminal's appearance and behavior, including
/// grid dimensions, font settings, scrollback buffer, and color scheme.
///
/// # Default Values
///
/// | Field | Default |
/// |-------|---------|
/// | `cols` | 80 |
/// | `rows` | 24 |
/// | `font_family` | "monospace" |
/// | `font_size` | 14px |
/// | `scrollback` | 10000 |
/// | `line_height_multiplier` | 1.2 |
/// | `padding` | 0px all sides |
/// | `colors` | Default palette |
///
/// # Example
///
/// ```ignore
/// use gpui::{Edges, px};
/// use gpui_terminal::{ColorPalette, TerminalConfig};
///
/// let config = TerminalConfig {
///     cols: 120,
///     rows: 40,
///     font_family: "JetBrains Mono".into(),
///     font_size: px(13.0),
///     scrollback: 50000,
///     line_height_multiplier: 1.1,
///     padding: Edges::all(px(10.0)),
///     colors: ColorPalette::builder()
///         .background(0x1a, 0x1a, 0x1a)
///         .foreground(0xe0, 0xe0, 0xe0)
///         .build(),
///     clear_background: false,
/// };
/// ```
///
/// # Runtime Updates
///
/// Configuration can be updated at runtime via [`TerminalView::update_config`].
/// This is useful for implementing features like dynamic font sizing:
///
/// ```ignore
/// terminal.update(cx, |terminal, cx| {
///     let mut config = terminal.config().clone();
///     config.font_size += px(1.0);
///     terminal.update_config(config, cx);
/// });
/// ```
#[derive(Clone, Debug)]
pub struct TerminalConfig {
    /// Number of columns (character width) in the terminal
    pub cols: usize,

    /// Number of rows (lines) in the terminal
    pub rows: usize,

    /// Font family name (e.g., "Fira Code", "JetBrains Mono")
    pub font_family: String,

    /// Font size in pixels
    pub font_size: Pixels,

    /// Maximum number of scrollback lines to keep in history
    pub scrollback: usize,

    /// Multiplier for line height to accommodate tall glyphs (e.g., nerd fonts)
    /// Default is 1.2 (20% extra height)
    pub line_height_multiplier: f32,

    /// Padding around the terminal content (top, right, bottom, left)
    /// The padding area renders with the terminal's background color
    pub padding: Edges<Pixels>,

    /// Color palette for terminal colors (16 ANSI colors, 256 extended colors,
    /// foreground, background, and cursor colors)
    pub colors: ColorPalette,

    /// Leave the default background unpainted, so whatever is behind the terminal shows.
    /// Colors a program sets itself are still drawn.
    pub clear_background: bool,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            font_family: "monospace".into(),
            font_size: px(14.0),
            scrollback: 10000,
            line_height_multiplier: 1.2,
            padding: Edges::all(px(0.0)),
            colors: ColorPalette::default(),
            clear_background: false,
        }
    }
}

/// Callback type for PTY resize notifications.
///
/// This callback is invoked when the terminal grid dimensions change,
/// typically due to window resizing. The callback receives the new
/// column and row counts.
///
/// # Arguments
///
/// * `cols` - New number of columns (characters wide)
/// * `rows` - New number of rows (lines tall)
///
/// # Thread Safety
///
/// This callback must be `Send + Sync` as it may be called from the render thread.
///
/// # Example
///
/// ```ignore
/// use portable_pty::PtySize;
///
/// let pty = Arc::new(Mutex::new(pty_master));
/// let pty_clone = pty.clone();
///
/// terminal.with_resize_callback(move |cols, rows| {
///     pty_clone.lock().resize(PtySize {
///         cols: cols as u16,
///         rows: rows as u16,
///         pixel_width: 0,
///         pixel_height: 0,
///     }).ok();
/// });
/// ```
pub type ResizeCallback = Box<dyn Fn(usize, usize) + Send + Sync>;

/// Callback type for key event interception.
///
/// This callback is invoked before the terminal processes a key event,
/// allowing you to intercept and handle specific key combinations.
///
/// # Arguments
///
/// * `event` - The key down event from GPUI
///
/// # Returns
///
/// * `true` - Consume the event (terminal will not process it)
/// * `false` - Let the terminal handle the event normally
///
/// # Thread Safety
///
/// This callback must be `Send + Sync`.
///
/// # Example
///
/// ```ignore
/// terminal.with_key_handler(|event| {
///     let keystroke = &event.keystroke;
///
///     // Intercept Ctrl++ for font size increase
///     if keystroke.modifiers.control && (keystroke.key == "+" || keystroke.key == "=") {
///         // Handle font size increase
///         return true; // Consume the event
///     }
///
///     // Intercept Ctrl+- for font size decrease
///     if keystroke.modifiers.control && keystroke.key == "-" {
///         // Handle font size decrease
///         return true;
///     }
///
///     false // Let terminal handle all other keys
/// });
/// ```
pub type KeyHandler = Box<dyn Fn(&KeyDownEvent) -> bool + Send + Sync>;

/// Callback for terminal bell events.
///
/// This callback is invoked when the terminal bell is triggered (BEL character,
/// ASCII 0x07), allowing you to play a sound or show a visual indicator.
///
/// # Arguments
///
/// * `window` - The GPUI window
/// * `cx` - The context for the TerminalView
///
/// # Example
///
/// ```ignore
/// terminal.with_bell_callback(|window, cx| {
///     // Option 1: Visual bell (flash the window or show an indicator)
///     // Option 2: Play a sound
///     // Option 3: Notify the user via system notification
/// });
/// ```
pub type BellCallback = Box<dyn Fn(&mut Context<TerminalView>)>;

/// Callback for terminal title changes.
///
/// This callback is invoked when the terminal title changes via escape sequences
/// (OSC 0, OSC 2), allowing you to update the window or tab title.
///
/// # Arguments
///
/// * `window` - The GPUI window
/// * `cx` - The context for the TerminalView
/// * `title` - The new title string
///
/// # Example
///
/// ```ignore
/// terminal.with_title_callback(|window, cx, title| {
///     // Update the window title
///     // Or update a tab label in a tabbed interface
///     println!("Terminal title changed to: {}", title);
/// });
/// ```
pub type TitleCallback = Box<dyn Fn(&mut Context<TerminalView>, &str)>;

/// Callback for clipboard store requests.
///
/// This callback is invoked when the terminal wants to store data to the clipboard
/// via OSC 52 escape sequence. Applications like tmux and vim can use this to
/// copy text to the system clipboard.
///
/// # Arguments
///
/// * `window` - The GPUI window
/// * `cx` - The context for the TerminalView
/// * `text` - The text to store in the clipboard
///
/// # Example
///
/// ```ignore
/// use gpui_terminal::Clipboard;
///
/// terminal.with_clipboard_store_callback(|window, cx, text| {
///     if let Ok(mut clipboard) = Clipboard::new() {
///         clipboard.copy(text).ok();
///     }
/// });
/// ```
pub type ClipboardStoreCallback = Box<dyn Fn(&mut Context<TerminalView>, &str)>;

/// Callback for terminal exit events.
///
/// This callback is invoked when the terminal process exits (e.g., shell exits,
/// process terminates). This is detected when the PTY reader reaches EOF.
///
/// # Arguments
///
/// * `window` - The GPUI window
/// * `cx` - The context for the TerminalView
///
/// # Example
///
/// ```ignore
/// terminal.with_exit_callback(|window, cx| {
///     // Option 1: Quit the application
///     cx.quit();
///
///     // Option 2: Close this terminal tab/pane
///     // terminal_manager.close_terminal(terminal_id);
///
///     // Option 3: Show an exit message
///     // show_notification("Terminal exited");
/// });
/// ```
pub type ExitCallback = Box<dyn Fn(&mut Context<TerminalView>)>;

/// The main terminal view component for GPUI applications.
///
/// `TerminalView` is a GPUI entity that implements the [`Render`] trait,
/// providing a complete terminal emulator that can be embedded in any GPUI application.
///
/// # Responsibilities
///
/// - **Terminal State**: Manages the grid, cursor, and colors via [`TerminalState`]
/// - **I/O Streams**: Reads from PTY stdout and writes to PTY stdin
/// - **Event Handling**: Processes keyboard, mouse, and resize events
/// - **Rendering**: Paints text, backgrounds, and cursor via [`TerminalRenderer`]
/// - **Callbacks**: Dispatches events to user-provided callbacks
///
/// # Creating a Terminal
///
/// Use [`TerminalView::new`] within a GPUI entity context:
///
/// ```ignore
/// let terminal = cx.new(|cx| {
///     TerminalView::new(writer, reader, config, cx)
///         .with_resize_callback(resize_callback)
///         .with_exit_callback(|_, cx| cx.quit())
/// });
/// ```
///
/// # Focus
///
/// The terminal must be focused to receive keyboard input:
///
/// ```ignore
/// terminal.read(cx).focus_handle().focus(window);
/// ```
///
/// # Callbacks
///
/// Configure behavior through builder methods:
///
/// - [`with_resize_callback`](Self::with_resize_callback) - PTY size changes
/// - [`with_exit_callback`](Self::with_exit_callback) - Process exit
/// - [`with_key_handler`](Self::with_key_handler) - Key event interception
/// - [`with_bell_callback`](Self::with_bell_callback) - Terminal bell
/// - [`with_title_callback`](Self::with_title_callback) - Title changes
/// - [`with_clipboard_store_callback`](Self::with_clipboard_store_callback) - Clipboard writes
///
/// # Thread Safety
///
/// `TerminalView` is not `Send` as it contains GPUI handles. The stdin writer
/// is internally wrapped in `Arc<parking_lot::Mutex<>>` for safe concurrent access.
pub struct TerminalView {
    mute: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The terminal state managing the grid and VTE parser
    state: TerminalState,

    /// The renderer for drawing terminal content
    renderer: TerminalRenderer,

    /// Focus handle for keyboard event handling
    focus_handle: FocusHandle,

    /// Writer for sending input to the terminal process
    stdin_writer: Arc<parking_lot::Mutex<Box<dyn Write + Send>>>,

    /// Receiver for terminal events from the event proxy
    event_rx: mpsc::Receiver<TerminalEvent>,

    /// Configuration used to create this terminal
    config: TerminalConfig,

    /// Async task that reads bytes and notifies the view (push-based)
    #[allow(dead_code)]
    _reader_task: Task<()>,

    /// Callback to notify the PTY about size changes
    resize_callback: Option<Arc<ResizeCallback>>,

    /// Optional callback to intercept key events before terminal processing
    key_handler: Option<Arc<KeyHandler>>,

    /// Callback for terminal bell events
    bell_callback: Option<BellCallback>,

    /// Callback for terminal title changes
    title_callback: Option<TitleCallback>,

    /// Callback for clipboard store requests
    clipboard_store_callback: Option<ClipboardStoreCallback>,

    /// Callback for terminal exit events
    exit_callback: Option<ExitCallback>,

    /// Fractional wheel lines not yet applied
    scroll_accum: f32,

    /// Last painted bounds and cell size, for mapping the mouse to cells
    geom: std::rc::Rc<std::cell::Cell<(Bounds<Pixels>, f32, f32)>>,

    /// True while the left button is held after starting a selection
    selecting: bool,

    /// Button whose press was reported to the application (mouse reporting), awaiting release
    reported_button: Option<MouseButton>,

    /// Last cell reported for mouse motion, to report each cell once
    reported_cell: Option<(usize, usize)>,

    /// Focus state last told to the application (focus in/out reporting)
    told_focus: Option<bool>,

    /// A grid size seen while painting that has not been applied yet, and since when. Sizes
    /// settle before the PTY hears about them, so an animated tile sends one resize, not twenty.
    pending_size: std::rc::Rc<std::cell::Cell<Option<(usize, usize, std::time::Instant)>>>,

    /// Ask the running program for a full redraw at the first sizing (see `redraw_once_sized`).
    nudge: std::rc::Rc<std::cell::Cell<bool>>,

    /// Focus and blur subscriptions are in place.
    focus_watched: bool,

    /// False until the first paint has sized the grid (that one is applied at once).
    sized: std::rc::Rc<std::cell::Cell<bool>>,
}

impl TerminalView {
    /// Create a new terminal with provided I/O streams.
    ///
    /// This method initializes a new terminal emulator with the given stdin writer
    /// and stdout reader. It spawns a background task to read from stdout and
    /// process incoming bytes through the VTE parser.
    ///
    /// # Arguments
    ///
    /// * `stdin_writer` - Writer for sending input bytes to the terminal process
    /// * `stdout_reader` - Reader for receiving output bytes from the terminal process
    /// * `config` - Terminal configuration (dimensions, font, etc.)
    /// * `cx` - GPUI context for this view
    ///
    /// # Returns
    ///
    /// A new `TerminalView` instance ready to be rendered.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // In a GPUI window context:
    /// let terminal = cx.new(|cx| {
    ///     TerminalView::new(stdin_writer, stdout_reader, TerminalConfig::default(), cx)
    /// });
    /// ```
    pub fn new<W, R>(
        stdin_writer: W,
        stdout_reader: R,
        config: TerminalConfig,
        cx: &mut Context<Self>,
    ) -> Self
    where
        W: Write + Send + 'static,
        R: Read + Send + 'static,
    {
        // Create event channel for terminal events
        let (event_tx, event_rx) = mpsc::channel();

        // Clone event_tx for the reader task to send Exit event when PTY closes
        let exit_event_tx = event_tx.clone();

        // Wrap stdin writer in Arc<Mutex> for thread-safe access
        let stdin_writer = Arc::new(parking_lot::Mutex::new(
            Box::new(stdin_writer) as Box<dyn Write + Send>
        ));

        // Create event proxy for alacritty; replies go back through the same writer
        let event_proxy = GpuiEventProxy::new(event_tx).with_pty_writer(stdin_writer.clone());
        let mute = event_proxy.mute.clone();

        // Create terminal state
        *event_proxy.query_colors.lock() = Some(config.colors.clone());
        let state = TerminalState::with_scrollback(config.cols, config.rows, config.scrollback, event_proxy);

        // Create renderer with font settings and color palette
        let renderer = TerminalRenderer::new(
            config.font_family.clone(),
            config.font_size,
            config.line_height_multiplier,
            config.colors.clone(),
        );
        let renderer = TerminalRenderer { clear: config.clear_background, ..renderer };

        // Create focus handle
        let focus_handle = cx.focus_handle();

        // Create async channel for bytes (push-based notification)
        // Using flume instead of smol::channel because flume is executor-agnostic
        // and properly wakes GPUI's async executor when data arrives
        // Bounded: a flood of output (cat of a huge file) waits for the UI instead of piling up in memory.
        let (bytes_tx, bytes_rx) = flume::bounded::<Vec<u8>>(256);

        // Spawn background thread to read from stdout
        // This thread sends bytes through the async channel
        thread::spawn(move || {
            Self::read_stdout_blocking(stdout_reader, bytes_tx);
        });

        // Spawn async task that awaits on the channel and notifies the view
        // This is push-based: the task blocks until bytes arrive, then immediately notifies
        let reader_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                // Wait for bytes from the background reader (blocks until data arrives)
                match bytes_rx.recv_async().await {
                    Ok(bytes) => {
                        // Process bytes and notify the view
                        // Take everything already waiting, so a burst costs one repaint.
                        let mut bytes = bytes;
                        while bytes.len() < (1 << 20) {
                            match bytes_rx.try_recv() {
                                Ok(more) => bytes.extend_from_slice(&more),
                                Err(_) => break,
                            }
                        }
                        let result = this.update(cx, |view: &mut Self, cx: &mut Context<Self>| {
                            view.state.process_bytes(&bytes);
                            // Here, not only when painted: a tab in the background or a
                            // minimized tile still renames itself and still closes on exit.
                            view.process_events(cx);
                            cx.notify();
                        });
                        if result.is_err() {
                            // View was dropped, exit
                            break;
                        }
                    }
                    Err(_) => {
                        // Channel closed - PTY has finished, send Exit event
                        let _ = exit_event_tx.send(TerminalEvent::Exit);
                        // Notify view to process the Exit event
                        let _ = this.update(cx, |view, cx: &mut Context<Self>| {
                            view.process_events(cx);
                            cx.notify();
                        });
                        break;
                    }
                }
            }
        });

        Self {
            state,
            renderer,
            focus_handle,
            stdin_writer,
            event_rx,
            config,
            _reader_task: reader_task,
            resize_callback: None,
            key_handler: None,
            bell_callback: None,
            title_callback: None,
            clipboard_store_callback: None,
            exit_callback: None,
            scroll_accum: 0.0,
            geom: std::rc::Rc::new(std::cell::Cell::new((Bounds::default(), 8.0, 16.0))),
            selecting: false,
            reported_button: None,
            reported_cell: None,
            told_focus: None,
            pending_size: Default::default(),
            focus_watched: false,
            nudge: Default::default(),
            sized: Default::default(),
            mute,
        }
    }

    /// Feed saved output (a reattached session) without answering any of its queries.
    pub fn replay(&mut self, bytes: &[u8]) {
        use std::sync::atomic::Ordering;
        self.mute.store(true, Ordering::SeqCst);
        self.state.process_bytes(bytes);
        self.mute.store(false, Ordering::SeqCst);
    }

    /// After a replay: once the first paint has sized the grid, tell the PTY a size one row off
    /// and then the real one, so the program running in it redraws for this window.
    pub fn redraw_once_sized(&mut self) {
        self.nudge.set(true);
    }

    /// Set a callback to be invoked when the terminal is resized.
    ///
    /// This callback should resize the underlying PTY to match the new dimensions.
    /// The callback receives (cols, rows) as arguments.
    ///
    /// # Arguments
    ///
    /// * `callback` - A function that will be called with (cols, rows) on resize
    pub fn with_resize_callback(
        mut self,
        callback: impl Fn(usize, usize) + Send + Sync + 'static,
    ) -> Self {
        self.resize_callback = Some(Arc::new(Box::new(callback)));
        self
    }

    /// Set a callback to intercept key events before terminal processing.
    ///
    /// The callback receives the key event and should return `true` to consume
    /// the event (prevent the terminal from processing it), or `false` to allow
    /// normal terminal processing.
    ///
    /// # Arguments
    ///
    /// * `handler` - A function that receives key events and returns whether to consume them
    ///
    /// # Example
    ///
    /// ```ignore
    /// terminal.with_key_handler(|event| {
    ///     // Handle Ctrl++ to increase font size
    ///     if event.keystroke.modifiers.control && event.keystroke.key == "+" {
    ///         // Handle the event
    ///         return true; // Consume the event
    ///     }
    ///     false // Let terminal handle it
    /// })
    /// ```
    pub fn with_key_handler(
        mut self,
        handler: impl Fn(&KeyDownEvent) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.key_handler = Some(Arc::new(Box::new(handler)));
        self
    }

    /// Set a callback to be invoked when the terminal bell is triggered.
    ///
    /// The callback receives a mutable reference to the window and context,
    /// allowing you to play a sound or show a visual indicator.
    ///
    /// # Arguments
    ///
    /// * `callback` - A function that will be called when the bell is triggered
    ///
    /// # Example
    ///
    /// ```ignore
    /// terminal.with_bell_callback(|window, cx| {
    ///     // Play a sound or flash the screen
    /// })
    /// ```
    pub fn with_bell_callback(
        mut self,
        callback: impl Fn(&mut Context<TerminalView>) + 'static,
    ) -> Self {
        self.bell_callback = Some(Box::new(callback));
        self
    }

    /// Set a callback to be invoked when the terminal title changes.
    ///
    /// The callback receives a mutable reference to the window and context,
    /// along with the new title string.
    ///
    /// # Arguments
    ///
    /// * `callback` - A function that will be called with the new title
    ///
    /// # Example
    ///
    /// ```ignore
    /// terminal.with_title_callback(|window, cx, title| {
    ///     // Update window title or tab title
    /// })
    /// ```
    pub fn with_title_callback(
        mut self,
        callback: impl Fn(&mut Context<TerminalView>, &str) + 'static,
    ) -> Self {
        self.title_callback = Some(Box::new(callback));
        self
    }

    /// Set a callback to be invoked when the terminal wants to store data to the clipboard.
    ///
    /// The callback receives a mutable reference to the window and context,
    /// along with the text to store. This is typically triggered by OSC 52 escape sequences.
    ///
    /// # Arguments
    ///
    /// * `callback` - A function that will be called with the text to store
    ///
    /// # Example
    ///
    /// ```ignore
    /// terminal.with_clipboard_store_callback(|window, cx, text| {
    ///     // Store text to system clipboard
    /// })
    /// ```
    pub fn with_clipboard_store_callback(
        mut self,
        callback: impl Fn(&mut Context<TerminalView>, &str) + 'static,
    ) -> Self {
        self.clipboard_store_callback = Some(Box::new(callback));
        self
    }

    /// Set a callback to be invoked when the terminal process exits.
    ///
    /// The callback receives a mutable reference to the window and context,
    /// allowing you to close the terminal view or show an exit message.
    ///
    /// # Arguments
    ///
    /// * `callback` - A function that will be called when the process exits
    ///
    /// # Example
    ///
    /// ```ignore
    /// terminal.with_exit_callback(|window, cx| {
    ///     // Close the terminal tab or show exit message
    /// })
    /// ```
    pub fn with_exit_callback(
        mut self,
        callback: impl Fn(&mut Context<TerminalView>) + 'static,
    ) -> Self {
        self.exit_callback = Some(Box::new(callback));
        self
    }

    /// Background thread that reads from stdout.
    ///
    /// This function runs in a background thread, continuously reading bytes
    /// from the stdout reader and sending them through the async channel.
    /// The async channel allows the main async task to be woken up immediately
    /// when data arrives (push-based).
    fn read_stdout_blocking<R: Read + Send + 'static>(
        mut stdout_reader: R,
        bytes_tx: flume::Sender<Vec<u8>>,
    ) {
        let mut buffer = [0u8; 16384];
        let debug = cfg!(debug_assertions) && std::env::var_os("HG_DEBUG").is_some();

        loop {
            match stdout_reader.read(&mut buffer) {
                Ok(0) => {
                    // EOF - channel will be dropped, signaling completion
                    break;
                }
                Ok(n) => {
                    if debug {
                        eprintln!("pty read {n}: {:?}", String::from_utf8_lossy(&buffer[..n.min(80)]));
                    }
                    // Send bytes to the async task
                    let bytes = buffer[..n].to_vec();
                    if bytes_tx.send(bytes).is_err() {
                        break; // Channel closed
                    }
                }
                Err(e) => {
                    if debug {
                        eprintln!("pty read error: {e}");
                    }
                    break;
                }
            }
        }
    }

    /// Handle keyboard input events.
    ///
    /// Converts GPUI keystrokes to terminal escape sequences and writes them
    /// to the stdin writer. If a key handler is set and returns true, the event
    /// is consumed and not sent to the terminal.
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        // Check if key handler wants to consume this event
        if let Some(ref handler) = self.key_handler
            && handler(event)
        {
            return; // Event consumed by handler
        }

        let mode = self.state.mode();
        if let Some(scroll) = history_scroll(&event.keystroke, mode) {
            self.state.with_term_mut(|t| t.scroll_display(scroll));
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if let Some(bytes) = keystroke_to_bytes(&event.keystroke, mode) {
            self.state.with_term_mut(|t| {
                t.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
                t.selection = None;
            });
            let mut writer = self.stdin_writer.lock();
            let _ = writer.write_all(&bytes);
            let _ = writer.flush();
            // Input may have no echo, e.g. at a password prompt.
            cx.notify();
        }
    }

    /// Map a window position to a grid point (accounting for scrollback).
    fn point_at(&self, pos: Point<Pixels>) -> (alacritty_terminal::index::Point, alacritty_terminal::index::Side) {
        use alacritty_terminal::index::{Column, Line, Point as AP, Side};
        let (b, cw, ch) = self.geom.get();
        let pad = self.config.padding;
        let x: f32 = (pos.x - b.origin.x - pad.left).into();
        let y: f32 = (pos.y - b.origin.y - pad.top).into();
        let cols = self.state.cols().max(1);
        let rows = self.state.rows().max(1);
        let fc = (x / cw).max(0.0);
        let col = (fc as usize).min(cols - 1);
        let row = ((y / ch).max(0.0) as usize).min(rows - 1);
        let side = if fc.fract() > 0.5 { Side::Right } else { Side::Left };
        let offset = self.state.with_term(|t| t.grid().display_offset()) as i32;
        (AP::new(Line(row as i32 - offset), Column(col)), side)
    }

    /// Selected text, if any.
    pub fn selection_text(&self) -> Option<String> {
        self.state.with_term(|t| t.selection_to_string()).filter(|s| !s.is_empty())
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.state.with_term_mut(|t| t.selection = None);
        cx.notify();
    }

    /// Viewport cell under a window position: (column, row), both 0-based.
    fn cell_at(&self, pos: Point<Pixels>) -> (usize, usize) {
        let (b, cw, ch) = self.geom.get();
        let pad = self.config.padding;
        let x: f32 = (pos.x - b.origin.x - pad.left).into();
        let y: f32 = (pos.y - b.origin.y - pad.top).into();
        let col = ((x / cw).max(0.0) as usize).min(self.state.cols().max(1) - 1);
        let row = ((y / ch).max(0.0) as usize).min(self.state.rows().max(1) - 1);
        (col, row)
    }

    /// True when the application asked for mouse events and Shift is not held (Shift keeps the
    /// mouse for selecting text, as in other terminals).
    fn mouse_reporting(&self, modifiers: &Modifiers) -> bool {
        use alacritty_terminal::term::TermMode;
        !modifiers.shift && self.state.mode().intersects(TermMode::MOUSE_MODE)
    }

    /// Send one mouse event to the application, SGR-encoded when it asked for that.
    fn report_mouse(&mut self, code: u8, pressed: bool, cell: (usize, usize), modifiers: &Modifiers) {
        use alacritty_terminal::term::TermMode;
        let mods = crate::mouse::encode_modifiers(false, modifiers.alt, modifiers.control);
        let (col, row) = cell;
        let bytes = if self.state.mode().contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{};{};{}{}", code | mods, col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes()
        } else {
            // Legacy encoding: one byte per coordinate, so it stops at column and row 223.
            if col >= 223 || row >= 223 {
                return;
            }
            let cb = if pressed { code } else { 3 } | mods;
            vec![0x1b, b'[', b'M', 32 + cb, 33 + col as u8, 33 + row as u8]
        };
        self.send_input(&bytes);
    }

    fn button_code(button: MouseButton) -> Option<u8> {
        match button {
            MouseButton::Left => Some(0),
            MouseButton::Middle => Some(1),
            MouseButton::Right => Some(2),
            _ => None,
        }
    }

    /// The link under a grid point: an OSC 8 hyperlink, or a URL found in the text (followed
    /// across wrapped lines).
    fn url_at(&self, point: alacritty_terminal::index::Point) -> Option<String> {
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::index::{Column, Line};
        use alacritty_terminal::term::cell::Flags;
        self.state.with_term(|t| {
            let grid = t.grid();
            if let Some(link) = grid[point].hyperlink() {
                return Some(link.uri().to_string());
            }
            let cols = grid.columns();
            let wraps = |line: Line| grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
            let (top, bottom) = (grid.topmost_line(), grid.bottommost_line());
            let mut first = point.line;
            while first > top && point.line.0 - first.0 < 12 && wraps(first - 1) {
                first -= 1;
            }
            let mut last = point.line;
            while last < bottom && last.0 - point.line.0 < 12 && wraps(last) {
                last += 1;
            }
            let mut text: Vec<char> = Vec::new();
            let mut line = first;
            while line <= last {
                for c in 0..cols {
                    let cell = &grid[line][Column(c)];
                    text.push(if cell.c == '\0' { ' ' } else { cell.c });
                }
                line += 1;
            }
            let index = ((point.line.0 - first.0) as usize) * cols + point.column.0;
            find_url(&text, index)
        })
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use alacritty_terminal::selection::{Selection, SelectionType};
        window.focus(&self.focus_handle);
        // Ctrl+click opens the link under the pointer.
        if event.button == MouseButton::Left && event.modifiers.control {
            let (point, _) = self.point_at(event.position);
            if let Some(url) = self.url_at(point) {
                cx.open_url(&url);
                return;
            }
        }
        if self.mouse_reporting(&event.modifiers) {
            if let Some(code) = Self::button_code(event.button) {
                let cell = self.cell_at(event.position);
                self.report_mouse(code, true, cell, &event.modifiers);
                self.reported_button = Some(event.button);
                self.reported_cell = Some(cell);
            }
            return;
        }
        match event.button {
            MouseButton::Left => {
                let (point, side) = self.point_at(event.position);
                if event.modifiers.shift && self.state.with_term(|t| t.selection.is_some()) {
                    // Shift+click stretches the selection to here.
                    self.state.with_term_mut(|t| {
                        if let Some(sel) = t.selection.as_mut() {
                            sel.update(point, side);
                        }
                    });
                } else {
                    let ty = match event.click_count {
                        0 | 1 => SelectionType::Simple,
                        2 => SelectionType::Semantic,
                        _ => SelectionType::Lines,
                    };
                    self.state.with_term_mut(|t| t.selection = Some(Selection::new(ty, point, side)));
                }
                self.selecting = true;
                cx.notify();
            }
            MouseButton::Right => {
                // Right click: copy the selection, or paste when nothing is selected.
                if let Some(text) = self.selection_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.clear_selection(cx);
                } else if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.paste(&text, cx);
                }
            }
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.paste(&text, cx);
                }
            }
            _ => {}
        }
    }

    fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reported_button == Some(event.button) {
            self.reported_button = None;
            if let Some(code) = Self::button_code(event.button) {
                let cell = self.cell_at(event.position);
                self.report_mouse(code, false, cell, &event.modifiers);
            }
            return;
        }
        if event.button != MouseButton::Left || !self.selecting {
            return;
        }
        self.selecting = false;
        // A plain click leaves an empty selection behind; drop it.
        if self.selection_text().is_none() {
            self.state.with_term_mut(|t| t.selection = None);
        }
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use alacritty_terminal::term::TermMode;
        if !self.selecting && self.mouse_reporting(&event.modifiers) {
            let mode = self.state.mode();
            let held = event.pressed_button.and_then(Self::button_code);
            let wanted = mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && held.is_some());
            let cell = self.cell_at(event.position);
            if wanted && self.reported_cell != Some(cell) {
                self.reported_cell = Some(cell);
                self.report_mouse(32 + held.unwrap_or(3), true, cell, &event.modifiers);
            }
            return;
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        // Dragging past the top or bottom edge scrolls the history along with the selection.
        let (b, _, ch) = self.geom.get();
        let pad = self.config.padding;
        let y: f32 = (event.position.y - b.origin.y - pad.top).into();
        let rows = self.state.rows() as f32;
        let beyond = if y < 0.0 { 1 } else if y > rows * ch { -1 } else { 0 };
        if beyond != 0 {
            self.state.with_term_mut(|t| t.scroll_display(alacritty_terminal::grid::Scroll::Delta(beyond)));
        }
        let (point, side) = self.point_at(event.position);
        self.state.with_term_mut(|t| {
            if let Some(sel) = t.selection.as_mut() {
                sel.update(point, side);
            }
        });
        cx.notify();
    }

    /// Wheel: mouse events for applications that asked for them, arrow keys on the alternate
    /// screen (less, man, vim), the scrollback otherwise.
    fn on_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use alacritty_terminal::term::TermMode;
        let cell_h: f32 = self.renderer.cell_height.into();
        let lines = match event.delta {
            ScrollDelta::Lines(p) => p.y * 3.0,
            ScrollDelta::Pixels(p) => f32::from(p.y) / cell_h.max(1.0),
        };
        self.scroll_accum += lines;
        let n = self.scroll_accum.trunc() as i32;
        if n == 0 {
            return;
        }
        self.scroll_accum -= n as f32;
        let mode = self.state.mode();
        if self.mouse_reporting(&event.modifiers) {
            let cell = self.cell_at(event.position);
            let code = if n > 0 { 64 } else { 65 };
            for _ in 0..n.unsigned_abs().min(12) {
                self.report_mouse(code, true, cell, &event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && !event.modifiers.shift {
            let up: &[u8] = if mode.contains(TermMode::APP_CURSOR) { b"\x1bOA" } else { b"\x1b[A" };
            let down: &[u8] = if mode.contains(TermMode::APP_CURSOR) { b"\x1bOB" } else { b"\x1b[B" };
            let seq = if n > 0 { up } else { down };
            let mut writer = self.stdin_writer.lock();
            for _ in 0..n.unsigned_abs().min(12) {
                let _ = writer.write_all(seq);
            }
            let _ = writer.flush();
        } else {
            self.state
                .with_term_mut(|t| t.scroll_display(alacritty_terminal::grid::Scroll::Delta(n)));
        }
        cx.notify();
    }

    /// Process pending terminal events.
    ///
    /// This method drains all available events from the event receiver
    /// and handles them appropriately. Note: bytes are processed in the
    /// async reader task, not here.
    fn process_events(&mut self, cx: &mut Context<Self>) {
        // Process terminal events (from alacritty event proxy)
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                TerminalEvent::Wakeup => {
                    // Terminal has new content - already handled by async task
                }
                TerminalEvent::Bell => {
                    if let Some(ref callback) = self.bell_callback {
                        callback(cx);
                    }
                }
                TerminalEvent::Title(title) => {
                    if let Some(ref callback) = self.title_callback {
                        callback(cx, &title);
                    }
                }
                TerminalEvent::ClipboardStore(text) => {
                    if let Some(ref callback) = self.clipboard_store_callback {
                        callback(cx, &text);
                    }
                }
                TerminalEvent::ClipboardLoad => {
                    // Terminal wants to load data from clipboard
                    // TODO: Implement clipboard integration
                }
                TerminalEvent::Exit => {
                    if let Some(ref callback) = self.exit_callback {
                        callback(cx);
                    }
                }
            }
        }
    }

    /// Paste text into the terminal, honoring bracketed paste mode.
    pub fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        use alacritty_terminal::term::TermMode;
        let bracketed = self.state.mode().contains(TermMode::BRACKETED_PASTE);
        let body = text.replace("\r\n", "\r").replace('\n', "\r");
        self.state.with_term_mut(|t| {
            t.scroll_display(Scroll::Bottom);
            t.selection = None;
        });
        let mut writer = self.stdin_writer.lock();
        if bracketed {
            let _ = writer.write_all(b"\x1b[200~");
            let _ = writer.write_all(body.replace('\x1b', "").as_bytes());
            let _ = writer.write_all(b"\x1b[201~");
        } else {
            let _ = writer.write_all(body.as_bytes());
        }
        let _ = writer.flush();
        cx.notify();
    }

    /// Write raw bytes to the terminal process, as if typed.
    pub fn send_input(&mut self, bytes: &[u8]) {
        let mut writer = self.stdin_writer.lock();
        let _ = writer.write_all(bytes);
        let _ = writer.flush();
    }

    /// Get the current terminal dimensions.
    ///
    /// # Returns
    ///
    /// A tuple of (columns, rows).
    pub fn dimensions(&self) -> (usize, usize) {
        (self.state.cols(), self.state.rows())
    }

    /// Resize the terminal to new dimensions.
    ///
    /// This method should be called when the terminal view size changes.
    /// It updates the internal grid and notifies the terminal process of the new size.
    ///
    /// # Arguments
    ///
    /// * `cols` - New number of columns
    /// * `rows` - New number of rows
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.state.resize(cols, rows);
    }

    /// Get the current terminal configuration.
    ///
    /// # Returns
    ///
    /// A reference to the current configuration.
    pub fn config(&self) -> &TerminalConfig {
        &self.config
    }

    /// Get the focus handle for this terminal view.
    ///
    /// # Returns
    ///
    /// A reference to the focus handle.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Update the terminal configuration.
    ///
    /// This method updates the terminal's configuration, including font settings,
    /// padding, and color palette. Changes take effect on the next render.
    ///
    /// # Arguments
    ///
    /// * `config` - The new configuration to apply
    /// * `cx` - The context for triggering a repaint
    pub fn update_config(&mut self, config: TerminalConfig, cx: &mut Context<Self>) {
        // Update renderer with new font settings and palette
        self.renderer.font_family = config.font_family.clone();
        self.renderer.font_size = config.font_size;
        self.renderer.line_height_multiplier = config.line_height_multiplier;
        self.renderer.palette = config.colors.clone();
        self.renderer.clear = config.clear_background;

        // Store the new config
        self.config = config;

        // Trigger a repaint - cell dimensions will be recalculated via measure_cell()
        cx.notify();
    }

    /// Calculate terminal dimensions from pixel bounds and cell size.
    ///
    /// Helper method to determine how many columns and rows fit in the given bounds.
    #[allow(dead_code)]
    fn calculate_dimensions(&self, bounds: Bounds<Pixels>) -> (usize, usize) {
        let width_f32: f32 = bounds.size.width.into();
        let height_f32: f32 = bounds.size.height.into();
        let cell_width_f32: f32 = self.renderer.cell_width.into();
        let cell_height_f32: f32 = self.renderer.cell_height.into();

        let cols = ((width_f32 / cell_width_f32) as usize).max(1);
        let rows = ((height_f32 / cell_height_f32) as usize).max(1);
        (cols, rows)
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Process any pending events
        self.process_events(cx);

        // Get terminal state and renderer for rendering
        let state_arc = self.state.term_arc();
        let renderer = self.renderer.clone();
        let resize_callback = self.resize_callback.clone();
        let padding = self.config.padding;
        if !self.focus_watched {
            // The cursor is solid or hollow by focus: repaint when it changes hands.
            self.focus_watched = true;
            let handle = self.focus_handle.clone();
            cx.on_focus(&handle, window, |_, _, cx| cx.notify()).detach();
            cx.on_blur(&handle, window, |_, _, cx| cx.notify()).detach();
        }
        let focused = self.focus_handle.is_focused(window);
        if self.told_focus != Some(focused) {
            // Applications that asked (vim, tmux, Claude Code) hear when the terminal gains or
            // loses the keyboard.
            let first = self.told_focus.is_none();
            self.told_focus = Some(focused);
            if !first && self.state.mode().contains(alacritty_terminal::term::TermMode::FOCUS_IN_OUT) {
                self.send_input(if focused { b"\x1b[I" } else { b"\x1b[O" });
            }
        }
        let geom = self.geom.clone();
        let pending_size = self.pending_size.clone();
        let sized = self.sized.clone();
        let nudge = self.nudge.clone();
        let bg = if self.config.clear_background { gpui::transparent_black() } else { self.config.colors.background() };

        div()
            .size_full()
            .bg(bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, _window, _cx| bounds,
                    move |bounds, _, window, cx| {
                        use alacritty_terminal::grid::Dimensions;

                        // Measure actual cell dimensions from the font
                        let mut measured_renderer = renderer.clone();
                        measured_renderer.focused = focused;
                        measured_renderer.measure_cell(window);

                        // Calculate available space after padding
                        let available_width: f32 =
                            (bounds.size.width - padding.left - padding.right).into();
                        let available_height: f32 =
                            (bounds.size.height - padding.top - padding.bottom).into();
                        let cell_width_f32: f32 = measured_renderer.cell_width.into();
                        let cell_height_f32: f32 = measured_renderer.cell_height.into();
                        geom.set((bounds, cell_width_f32, cell_height_f32));

                        let cols = ((available_width / cell_width_f32) as usize).max(1);
                        let rows = ((available_height / cell_height_f32) as usize).max(1);

                        // Helper struct implementing Dimensions for resize
                        struct TermSize {
                            cols: usize,
                            rows: usize,
                        }
                        impl Dimensions for TermSize {
                            fn total_lines(&self) -> usize {
                                self.rows
                            }
                            fn screen_lines(&self) -> usize {
                                self.rows
                            }
                            fn columns(&self) -> usize {
                                self.cols
                            }
                            fn last_column(&self) -> alacritty_terminal::index::Column {
                                alacritty_terminal::index::Column(self.cols.saturating_sub(1))
                            }
                            fn bottommost_line(&self) -> alacritty_terminal::index::Line {
                                alacritty_terminal::index::Line(self.rows as i32 - 1)
                            }
                            fn topmost_line(&self) -> alacritty_terminal::index::Line {
                                alacritty_terminal::index::Line(0)
                            }
                        }

                        // Resize the grid and the PTY once the size has held still for a moment.
                        let mut term = state_arc.lock();
                        let current = (term.columns(), term.screen_lines());
                        if (cols, rows) == current {
                            pending_size.set(None);
                            sized.set(true);
                            if nudge.replace(false) {
                                if let Some(ref callback) = resize_callback {
                                    callback(cols, rows.saturating_sub(1).max(1));
                                    callback(cols, rows);
                                }
                            }
                        } else {
                            let now = std::time::Instant::now();
                            let since = match pending_size.get() {
                                Some((c, r, t)) if (c, r) == (cols, rows) => t,
                                _ => now,
                            };
                            if !sized.get() || now.duration_since(since) >= std::time::Duration::from_millis(70) {
                                if let Some(ref callback) = resize_callback {
                                    callback(cols, rows);
                                }
                                term.resize(TermSize { cols, rows });
                                pending_size.set(None);
                                sized.set(true);
                                // The size changed anyway: the program redraws on its own.
                                nudge.set(false);
                            } else {
                                pending_size.set(Some((cols, rows, since)));
                                // Come back to apply it even if nothing else repaints.
                                window.request_animation_frame();
                            }
                        }

                        // Paint the terminal with measured dimensions
                        measured_renderer.paint(bounds, padding, &term, window, cx);
                    },
                )
                .size_full(),
            )
    }
}

/// The URL covering `index` in a line of characters, if any.
pub(crate) fn find_url(text: &[char], index: usize) -> Option<String> {
    const SCHEMES: [&str; 4] = ["https://", "http://", "file://", "ftp://"];
    let ends_url = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\'' | '`' | '│' | '┃' | '|');
    let mut start = 0;
    while start < text.len() && start <= index {
        let rest = &text[start..];
        let scheme = SCHEMES.iter().find(|s| rest.len() >= s.len() && s.chars().zip(rest).all(|(a, b)| a == *b));
        let Some(scheme) = scheme else {
            start += 1;
            continue;
        };
        let mut end = start + scheme.len();
        while end < text.len() && !ends_url(text[end]) {
            end += 1;
        }
        // Sentence punctuation after a link is not part of it; a closing bracket only when it
        // has an opening one inside.
        while end > start + scheme.len() {
            let last = text[end - 1];
            let url = &text[start..end];
            let unbalanced = |open: char, close: char| {
                url.iter().filter(|c| **c == close).count() > url.iter().filter(|c| **c == open).count()
            };
            let strip = matches!(last, '.' | ',' | ';' | ':' | '!' | '?')
                || (last == ')' && unbalanced('(', ')'))
                || (last == ']' && unbalanced('[', ']'))
                || (last == '}' && unbalanced('{', '}'));
            if !strip {
                break;
            }
            end -= 1;
        }
        if index < end && end > start + scheme.len() {
            return Some(text[start..end].iter().collect());
        }
        start = end.max(start + 1);
    }
    None
}

// Leave full-screen applications in control of their own navigation keys.
fn history_scroll(key: &Keystroke, mode: alacritty_terminal::term::TermMode) -> Option<Scroll> {
    let m = &key.modifiers;
    if !m.shift || m.control || m.alt || m.platform
        || mode.contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
    {
        return None;
    }
    match key.key.as_str() {
        "pageup" => Some(Scroll::PageUp),
        "pagedown" => Some(Scroll::PageDown),
        "home" => Some(Scroll::Top),
        "end" => Some(Scroll::Bottom),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{find_url, history_scroll, Keystroke, Scroll};
    use alacritty_terminal::term::TermMode;

    #[test]
    fn scrollback_shortcuts_preserve_application_keys() {
        let scroll = |s: &str| history_scroll(&Keystroke::parse(s).unwrap(), TermMode::empty());
        assert!(matches!(scroll("shift-pageup"), Some(Scroll::PageUp)));
        assert!(matches!(scroll("shift-pagedown"), Some(Scroll::PageDown)));
        assert!(matches!(scroll("shift-home"), Some(Scroll::Top)));
        assert!(matches!(scroll("shift-end"), Some(Scroll::Bottom)));
        for key in ["home", "pageup", "ctrl-shift-end", "alt-shift-home", "shift-up"] {
            assert!(scroll(key).is_none());
        }
        let key = Keystroke::parse("shift-pageup").unwrap();
        assert!(history_scroll(&key, TermMode::ALT_SCREEN).is_none());
    }

    fn at(text: &str, index: usize) -> Option<String> {
        find_url(&text.chars().collect::<Vec<_>>(), index)
    }

    #[test]
    fn finds_the_url_under_the_pointer() {
        let line = "see https://example.com/a?b=1, then (http://x.org/p_(q)) done";
        assert_eq!(at(line, 6).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(at(line, 28).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(at(line, 29), None);
        assert_eq!(at(line, 40).as_deref(), Some("http://x.org/p_(q)"));
        assert_eq!(at(line, 1), None);
        assert_eq!(at("https://", 2), None);
    }
}
