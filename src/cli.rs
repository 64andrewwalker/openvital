use chrono::NaiveDate;
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

#[derive(Parser)]
#[command(
    name = "openvital",
    version,
    about = "Agent-native health management CLI"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Output as human-readable text instead of JSON
    #[arg(long = "human", short = 'H', global = true)]
    pub human: bool,

    /// Override date (YYYY-MM-DD or RFC3339 timestamp)
    #[arg(long, global = true)]
    pub date: Option<String>,

    /// Minimal output (just confirmation or error)
    #[arg(long, short = 'q', global = true)]
    pub quiet: bool,

    /// Custom config file path
    #[arg(long = "config", global = true)]
    pub config_path: Option<String>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Initialize profile and data directory
    Init {
        /// Skip interactive setup, use defaults
        #[arg(long)]
        skip: bool,
        /// Unit system: metric (default) or imperial
        #[arg(long)]
        units: Option<String>,
    },

    /// Log, edit, delete, or purge metric entries
    #[command(args_conflicts_with_subcommands = true)]
    Log {
        #[command(subcommand)]
        action: Option<LogAction>,

        /// Metric type (e.g. weight, cardio, pain) or alias
        r#type: Option<String>,

        /// Metric value
        value: Option<String>,

        /// Free-text note
        #[arg(long)]
        note: Option<String>,

        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,

        /// Data source (default: manual)
        #[arg(long)]
        source: Option<String>,

        /// Batch entries: JSON array or simple "type:value,type:value" format
        #[arg(long, conflicts_with_all = ["type", "value"])]
        batch: Option<String>,
    },

    /// Show metric history
    Show {
        /// Metric type, alias, or "today"
        r#type: Option<String>,

        /// Number of recent entries to show
        #[arg(long)]
        last: Option<u32>,

        /// Show entries from this date
        #[arg(long)]
        from: Option<NaiveDate>,

        /// Show entries to this date
        #[arg(long)]
        to: Option<NaiveDate>,
    },

    /// Analyze trends and projections
    Trend {
        /// Metric type (e.g. weight, cardio)
        #[arg(required_unless_present = "correlate")]
        r#type: Option<String>,

        /// Period: daily, weekly, or monthly
        #[arg(long)]
        period: Option<String>,

        /// Number of periods to show
        #[arg(long)]
        last: Option<u32>,

        /// Correlation analysis between two metrics (comma-separated)
        #[arg(long)]
        correlate: Option<String>,
    },

    /// Quick daily status overview (alias: today)
    #[command(visible_alias = "today")]
    Status,

    /// Manage goals
    Goal {
        #[command(subcommand)]
        action: GoalAction,
    },

    /// Manage configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Manage personal baseline profile and nutrition targets
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },

    /// Track structured meals, nutrition totals, and meal presets
    Meal {
        #[command(subcommand)]
        action: MealAction,
    },

    /// Lightweight health & lifestyle notes
    Note {
        #[command(subcommand)]
        action: NoteAction,
    },

    /// Generate a report for a time period
    Report {
        /// Period: week or month
        #[arg(long)]
        period: Option<String>,

        /// Month in YYYY-MM format (for --period month)
        #[arg(long)]
        month: Option<String>,

        /// Start date
        #[arg(long)]
        from: Option<NaiveDate>,

        /// End date
        #[arg(long)]
        to: Option<NaiveDate>,
    },

    /// Export data for backup or analysis
    Export {
        /// Output format: csv or json
        #[arg(long, default_value = "json")]
        format: String,

        /// Output file path (stdout if omitted)
        #[arg(long)]
        output: Option<String>,

        /// Filter by metric type
        #[arg(long)]
        r#type: Option<String>,

        /// Filter from date
        #[arg(long)]
        from: Option<NaiveDate>,

        /// Filter to date
        #[arg(long)]
        to: Option<NaiveDate>,

        /// Include medication records in export
        #[arg(long)]
        with_medications: bool,
    },

    /// Import data from external sources
    Import {
        /// Source format: csv, json, apple-health
        #[arg(long)]
        source: String,

        /// Input file path
        #[arg(long)]
        file: String,
    },

    /// Manage medications
    Med {
        #[command(subcommand)]
        action: MedAction,
    },

    /// Detect anomalous health readings against personal baselines
    Anomaly {
        /// Metric type to check (all if omitted)
        r#type: Option<String>,

        /// Baseline window in days (default: 30)
        #[arg(long, default_value = "30")]
        days: u32,

        /// Sensitivity: relaxed, moderate, strict (default: moderate)
        #[arg(long, default_value = "moderate")]
        threshold: String,
    },

    /// AI health briefing — complete health state in one response
    Context {
        /// Lookback window in days (default: 7)
        #[arg(long, default_value = "7")]
        days: u32,

        /// Filter to specific metric types (comma-separated)
        #[arg(long)]
        types: Option<String>,
    },

    /// Generate shell completions
    Completions {
        /// Shell to generate completions for
        shell: Shell,
    },
}

#[derive(Subcommand)]
pub enum LogAction {
    /// Log a single metric entry unambiguously (use for metric names like edit, delete, purge, or add)
    Add {
        /// Metric type (e.g. weight, cardio, edit, delete) or alias
        r#type: String,
        /// Metric value
        value: String,
        /// Free-text note
        #[arg(long)]
        note: Option<String>,
        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,
        /// Data source (default: manual)
        #[arg(long)]
        source: Option<String>,
    },
    /// Delete a single log entry by ID
    Delete {
        /// Entry ID to delete
        id: String,
    },
    /// Partially edit an existing log entry by ID
    Edit {
        /// Entry ID to edit
        id: String,
        /// New metric value
        #[arg(long)]
        value: Option<f64>,
        /// New note (pass empty string "" to clear)
        #[arg(long)]
        note: Option<String>,
        /// New comma-separated tags (pass empty string "" to clear)
        #[arg(long)]
        tags: Option<String>,
    },
    /// Purge log entries strictly before a date (dry-run unless --yes is passed)
    Purge {
        /// Delete entries strictly before this date (YYYY-MM-DD)
        #[arg(long)]
        before: NaiveDate,
        /// Confirm deletion (without --yes, performs a safe dry-run)
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum GoalAction {
    /// Set a goal for a metric type
    Set {
        /// Metric type (e.g. weight, cardio, water)
        r#type: String,
        /// Target value (positional)
        #[arg(value_name = "TARGET_POS")]
        target_pos: Option<f64>,
        /// Direction (positional): above, below, or equal
        #[arg(value_name = "DIRECTION_POS")]
        direction_pos: Option<String>,
        /// Timeframe (positional): daily, weekly, or monthly
        #[arg(value_name = "TIMEFRAME_POS")]
        timeframe_pos: Option<String>,
        /// Target value (named)
        #[arg(long)]
        target: Option<f64>,
        /// Direction: above, below, or equal (named)
        #[arg(long)]
        direction: Option<String>,
        /// Timeframe: daily, weekly, or monthly (named)
        #[arg(long)]
        timeframe: Option<String>,
    },
    /// Check goal status
    Status {
        /// Optional metric type to filter
        r#type: Option<String>,
    },
    /// Remove a goal
    Remove {
        /// Goal ID or metric type to remove
        goal_id: String,
    },
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Show current configuration
    Show,
    /// Set a config value
    Set {
        /// Config key (e.g. timezone, height, birth_year, alias.w)
        key: String,
        /// Config value
        value: String,
    },
}

#[derive(Subcommand)]
pub enum ProfileAction {
    /// Show personal baseline profile and targets
    Show,
    /// Set one or more personal profile fields
    Set(Box<ProfileSetCli>),
}

#[derive(clap::Args)]
pub struct ProfileSetCli {
    /// Height in cm
    #[arg(long = "height-cm", alias = "height")]
    pub height_cm: Option<f64>,
    /// Biological sex (e.g. male, female, other)
    #[arg(long)]
    pub sex: Option<String>,
    /// Birth year (e.g. 1995)
    #[arg(long = "birth-year")]
    pub birth_year: Option<u16>,
    /// Activity level (e.g. sedentary, light, moderate, active, very_active)
    #[arg(long = "activity-level")]
    pub activity_level: Option<String>,
    /// Daily calorie budget (kcal)
    #[arg(long = "calorie-budget")]
    pub calorie_budget: Option<f64>,
    /// Daily protein target (grams)
    #[arg(long = "protein-target-g", alias = "protein-target")]
    pub protein_target_g: Option<f64>,
    /// Daily fat limit (grams)
    #[arg(long = "fat-limit-g", alias = "fat-limit")]
    pub fat_limit_g: Option<f64>,
    /// Daily fruit limit (grams)
    #[arg(long = "fruit-limit-g", alias = "fruit-limit")]
    pub fruit_limit_g: Option<f64>,
    /// Comma-separated dietary rules
    #[arg(long = "dietary-rules")]
    pub dietary_rules: Option<String>,
    /// Comma-separated medical conditions
    #[arg(long)]
    pub conditions: Option<String>,
    /// Primary exercise type
    #[arg(long = "primary-exercise")]
    pub primary_exercise: Option<String>,
}

#[derive(Subcommand)]
pub enum MealAction {
    /// Add a structured meal entry (or instantiate from a --preset)
    Add {
        /// Meal slot: breakfast, lunch, dinner, or snack
        #[arg(long)]
        slot: Option<String>,
        /// Meal name/description
        #[arg(long)]
        name: Option<String>,
        /// Calories (kcal)
        #[arg(long)]
        kcal: Option<f64>,
        /// Protein (grams)
        #[arg(long)]
        protein: Option<f64>,
        /// Carbohydrates (grams)
        #[arg(long)]
        carbs: Option<f64>,
        /// Fat (grams)
        #[arg(long)]
        fat: Option<f64>,
        /// Vegetables weight (grams)
        #[arg(long)]
        veggies: Option<f64>,
        /// Dietary fiber (grams)
        #[arg(long)]
        fiber: Option<f64>,
        /// Fruit weight (grams)
        #[arg(long = "fruit-g")]
        fruit_g: Option<f64>,
        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,
        /// Free-text note
        #[arg(long)]
        note: Option<String>,
        /// Data source (default: manual)
        #[arg(long)]
        source: Option<String>,
        /// Saved preset name to start from
        #[arg(long)]
        preset: Option<String>,
        /// Multiplier for preset nutrition values (e.g. 1.5)
        #[arg(long)]
        scale: Option<f64>,
    },
    /// List meals for a specific date or last N days
    List {
        /// Show meals from the last N days (inclusive of today)
        #[arg(long)]
        days: Option<u32>,
    },
    /// Show aggregated nutrition totals and remaining budget for a date
    Summary,
    /// Edit an existing meal by ID
    Edit {
        /// Meal ID to edit
        id: String,
        #[arg(long)]
        slot: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        kcal: Option<f64>,
        #[arg(long)]
        protein: Option<f64>,
        #[arg(long)]
        carbs: Option<f64>,
        #[arg(long)]
        fat: Option<f64>,
        #[arg(long)]
        veggies: Option<f64>,
        #[arg(long)]
        fiber: Option<f64>,
        #[arg(long = "fruit-g")]
        fruit_g: Option<f64>,
        #[arg(long)]
        tags: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        source: Option<String>,
    },
    /// Delete a meal by ID
    Delete {
        /// Meal ID to delete
        id: String,
    },
    /// Manage reusable meal presets
    Preset {
        #[command(subcommand)]
        action: MealPresetAction,
    },
}

#[derive(Subcommand)]
pub enum MealPresetAction {
    /// Save a new meal preset
    Add {
        /// Unique preset name
        #[arg(long)]
        name: String,
        /// Default meal slot: breakfast, lunch, dinner, or snack
        #[arg(long)]
        slot: Option<String>,
        /// Calories (kcal)
        #[arg(long)]
        kcal: Option<f64>,
        /// Protein (grams)
        #[arg(long)]
        protein: Option<f64>,
        /// Carbohydrates (grams)
        #[arg(long)]
        carbs: Option<f64>,
        /// Fat (grams)
        #[arg(long)]
        fat: Option<f64>,
        /// Vegetables weight (grams)
        #[arg(long)]
        veggies: Option<f64>,
        /// Dietary fiber (grams)
        #[arg(long)]
        fiber: Option<f64>,
        /// Fruit weight (grams)
        #[arg(long = "fruit-g")]
        fruit_g: Option<f64>,
        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,
        /// Default note
        #[arg(long)]
        note: Option<String>,
    },
    /// List saved meal presets
    List,
    /// Delete a saved meal preset by name or ID
    Delete {
        /// Preset name or ID
        name_or_id: String,
    },
}

#[derive(Subcommand)]
pub enum NoteAction {
    /// Add a health or lifestyle note
    Add {
        /// Note text (positional)
        text_pos: Option<String>,
        /// Note text (named alternative)
        #[arg(long = "text")]
        text_flag: Option<String>,
        /// Category: feeling, diet, med, shopping, or general
        #[arg(long, default_value = "general")]
        category: String,
        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,
    },
    /// List saved notes
    List {
        /// Show notes from the last N days
        #[arg(long)]
        days: Option<u32>,
        /// Maximum number of notes to return
        #[arg(long)]
        limit: Option<usize>,
        /// Filter by category (feeling, diet, med, shopping, general)
        #[arg(long)]
        category: Option<String>,
        /// Filter by tag
        #[arg(long)]
        tag: Option<String>,
    },
    /// Delete a note by ID
    Delete {
        /// Note ID to delete
        id: String,
    },
}

#[derive(Subcommand)]
pub enum MedAction {
    /// Add a medication to the active list
    Add {
        /// Medication name (e.g., "ibuprofen")
        name: String,
        /// Dosage (e.g., "400mg", "5ml", "thin layer")
        #[arg(long)]
        dose: Option<String>,
        /// Frequency: daily, 2x_daily, 3x_daily, weekly, as_needed
        #[arg(long)]
        freq: String,
        /// Administration route (default: oral)
        #[arg(long, default_value = "oral")]
        route: String,
        /// Notes (e.g., "take with food")
        #[arg(long)]
        note: Option<String>,
        /// Start date (default: today)
        #[arg(long)]
        started: Option<NaiveDate>,
        /// Comma-separated schedule slots (e.g. morning,evening)
        #[arg(long)]
        schedule: Option<String>,
        /// Timing relative to meals/sleep: with_food, before_meal, after_meal, before_bed, any
        #[arg(long)]
        timing: Option<String>,
        /// Remaining pill/dose count
        #[arg(long)]
        stock: Option<i64>,
        /// Low-stock refill alert threshold
        #[arg(long = "refill-at")]
        refill_at: Option<i64>,
    },
    /// Edit an active medication's settings (schedule, timing, stock, dose, etc.)
    Edit {
        /// Medication name
        name: String,
        #[arg(long)]
        dose: Option<String>,
        #[arg(long)]
        freq: Option<String>,
        #[arg(long)]
        route: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Comma-separated schedule slots (e.g. morning,evening)
        #[arg(long)]
        schedule: Option<String>,
        /// Timing: with_food, before_meal, after_meal, before_bed, any
        #[arg(long)]
        timing: Option<String>,
        /// Remaining pill/dose count
        #[arg(long)]
        stock: Option<i64>,
        /// Low-stock refill alert threshold
        #[arg(long = "refill-at")]
        refill_at: Option<i64>,
    },
    /// Record a dose taken (decrements stock if tracked)
    Take {
        /// Medication name
        name: String,
        /// Override dose for this intake
        #[arg(long)]
        dose: Option<String>,
        /// Note for this intake
        #[arg(long)]
        note: Option<String>,
        /// Comma-separated tags (e.g. morning)
        #[arg(long)]
        tags: Option<String>,
    },
    /// Show medications/doses still due today (or on --date)
    Due,
    /// List medications (active by default)
    List {
        /// Include stopped medications
        #[arg(long)]
        all: bool,
    },
    /// Mark a medication as stopped
    Stop {
        /// Medication name
        name: String,
        /// Reason for stopping
        #[arg(long)]
        reason: Option<String>,
    },
    /// Delete a medication record
    Remove {
        /// Medication name
        name: String,
        /// Skip confirmation prompt
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// View adherence status
    Status {
        /// Medication name (all if omitted)
        name: Option<String>,
        /// Show adherence for last N days (default: 7)
        #[arg(long, default_value = "7")]
        last: u32,
    },
}

/// Generate shell completions and print to stdout.
pub fn print_completions(shell: Shell) {
    let mut cmd = Cli::command();
    clap_complete::generate(shell, &mut cmd, "openvital", &mut std::io::stdout());
}
