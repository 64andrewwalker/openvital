mod cli;
mod cmd;

use anyhow::anyhow;
use clap::Parser;
use cli::{
    Cli, Commands, ConfigAction, GoalAction, LogAction, MealAction, MealPresetAction, MedAction,
    NoteAction, ProfileAction,
};
use openvital::core::meal::{AddMealParams, AddPresetParams, EditMealParams};
use openvital::core::med::EditMedicationParams;
use std::process;

fn main() {
    let cli = Cli::parse();

    if let Some(ref cfg_path) = cli.config_path {
        openvital::models::config::Config::set_path_override(Some(std::path::PathBuf::from(
            cfg_path,
        )));
    }

    let result = match cli.command {
        Commands::Init { skip, units } => cmd::init::run(skip, units.as_deref()),
        Commands::Log {
            action,
            r#type,
            value,
            note,
            tags,
            source,
            batch,
        } => match action {
            Some(LogAction::Add {
                r#type,
                value,
                note,
                tags,
                source,
            }) => cmd::log::run(
                &r#type,
                &value,
                note.as_deref(),
                tags.as_deref(),
                source.as_deref(),
                cli.date.as_deref(),
                cli.human,
            ),
            Some(LogAction::Delete { id }) => cmd::log::run_delete(&id, cli.human),
            Some(LogAction::Edit {
                id,
                value,
                note,
                tags,
            }) => cmd::log::run_edit(
                &id,
                value,
                note.as_deref(),
                tags.as_deref(),
                cli.date.as_deref(),
                cli.human,
            ),
            Some(LogAction::Purge { before, yes }) => cmd::log::run_purge(before, yes, cli.human),
            None => {
                if let Some(batch_json) = batch {
                    cmd::log::run_batch(&batch_json, cli.date.as_deref(), cli.human)
                } else {
                    match (r#type.as_deref(), value.as_deref()) {
                        (Some(t), Some(v)) => cmd::log::run(
                            t,
                            v,
                            note.as_deref(),
                            tags.as_deref(),
                            source.as_deref(),
                            cli.date.as_deref(),
                            cli.human,
                        ),
                        (None, _) => Err(anyhow!(
                            "metric type and value are required (or use --batch, add, delete, edit, purge)"
                        )),
                        (Some(_), None) => Err(anyhow!("metric value is required")),
                    }
                }
            }
        },
        Commands::Show {
            r#type,
            last,
            from,
            to,
        } => cmd::show::run(
            r#type.as_deref(),
            last,
            cli.date.as_deref(),
            from,
            to,
            cli.human,
        ),
        Commands::Trend {
            r#type,
            period,
            last,
            correlate,
        } => {
            if let Some(corr) = correlate {
                cmd::trend::run_correlate(&corr, last, cli.human)
            } else {
                let t = r#type.as_deref().expect("type is required");
                cmd::trend::run(t, period.as_deref(), last, cli.human)
            }
        }
        Commands::Status => cmd::status::run(cli.human),
        Commands::Goal { action } => match action {
            GoalAction::Set {
                r#type,
                target_pos,
                direction_pos,
                timeframe_pos,
                target,
                direction,
                timeframe,
            } => match (
                target.or(target_pos),
                direction.or(direction_pos),
                timeframe.or(timeframe_pos),
            ) {
                (Some(t), Some(d), Some(tf)) => cmd::goal::run_set(&r#type, t, &d, &tf, cli.human),
                (None, _, _) => Err(anyhow!("target is required (use positional or --target)")),
                (_, None, _) => Err(anyhow!(
                    "direction is required (use positional or --direction)"
                )),
                (_, _, None) => Err(anyhow!(
                    "timeframe is required (use positional or --timeframe)"
                )),
            },
            GoalAction::Status { r#type } => cmd::goal::run_status(r#type.as_deref(), cli.human),
            GoalAction::Remove { goal_id } => cmd::goal::run_remove(&goal_id, cli.human),
        },
        Commands::Config { action } => match action {
            ConfigAction::Show => cmd::config::run_show(cli.human),
            ConfigAction::Set { key, value } => cmd::config::run_set(&key, &value),
        },
        Commands::Profile { action } => match action {
            ProfileAction::Show => cmd::profile::run_show(cli.human),
            ProfileAction::Set(args) => cmd::profile::run_set(
                cmd::profile::ProfileSetArgs {
                    height_cm: args.height_cm,
                    sex: args.sex,
                    birth_year: args.birth_year,
                    activity_level: args.activity_level,
                    calorie_budget: args.calorie_budget,
                    protein_target_g: args.protein_target_g,
                    fat_limit_g: args.fat_limit_g,
                    fruit_limit_g: args.fruit_limit_g,
                    dietary_rules: args.dietary_rules,
                    conditions: args.conditions,
                    primary_exercise: args.primary_exercise,
                },
                cli.human,
            ),
        },
        Commands::Meal { action } => match action {
            MealAction::Add {
                slot,
                name,
                kcal,
                protein,
                carbs,
                fat,
                veggies,
                fiber,
                fruit_g,
                tags,
                note,
                source,
                preset,
                scale,
            } => cmd::meal::run_add(
                AddMealParams {
                    slot: slot.as_deref(),
                    name: name.as_deref(),
                    kcal,
                    protein_g: protein,
                    carbs_g: carbs,
                    fat_g: fat,
                    veggies_g: veggies,
                    fiber_g: fiber,
                    fruit_g,
                    tags: tags.as_deref(),
                    note: note.as_deref(),
                    date: cli.date.as_deref(),
                    source: source.as_deref(),
                    preset: preset.as_deref(),
                    scale,
                },
                cli.human,
            ),
            MealAction::List { days } => cmd::meal::run_list(cli.date.as_deref(), days, cli.human),
            MealAction::Summary => cmd::meal::run_summary(cli.date.as_deref(), cli.human),
            MealAction::Edit {
                id,
                slot,
                name,
                kcal,
                protein,
                carbs,
                fat,
                veggies,
                fiber,
                fruit_g,
                tags,
                note,
                source,
            } => cmd::meal::run_edit(
                &id,
                EditMealParams {
                    slot: slot.as_deref(),
                    name: name.as_deref(),
                    kcal,
                    protein_g: protein,
                    carbs_g: carbs,
                    fat_g: fat,
                    veggies_g: veggies,
                    fiber_g: fiber,
                    fruit_g,
                    tags: tags.as_deref(),
                    note: note.as_deref(),
                    date: cli.date.as_deref(),
                    source: source.as_deref(),
                },
                cli.human,
            ),
            MealAction::Delete { id } => cmd::meal::run_delete(&id, cli.human),
            MealAction::Preset { action } => match action {
                MealPresetAction::Add {
                    name,
                    slot,
                    kcal,
                    protein,
                    carbs,
                    fat,
                    veggies,
                    fiber,
                    fruit_g,
                    tags,
                    note,
                } => cmd::meal::run_preset_add(
                    AddPresetParams {
                        name: &name,
                        slot: slot.as_deref(),
                        kcal,
                        protein_g: protein,
                        carbs_g: carbs,
                        fat_g: fat,
                        veggies_g: veggies,
                        fiber_g: fiber,
                        fruit_g,
                        tags: tags.as_deref(),
                        note: note.as_deref(),
                    },
                    cli.human,
                ),
                MealPresetAction::List => cmd::meal::run_preset_list(cli.human),
                MealPresetAction::Delete { name_or_id } => {
                    cmd::meal::run_preset_delete(&name_or_id, cli.human)
                }
            },
        },
        Commands::Note { action } => match action {
            NoteAction::Add {
                text_pos,
                text_flag,
                category,
                tags,
            } => match text_flag.or(text_pos) {
                Some(text) => cmd::note::run_add(
                    &text,
                    &category,
                    tags.as_deref(),
                    cli.date.as_deref(),
                    cli.human,
                ),
                None => Err(anyhow!("note text is required (positional or --text)")),
            },
            NoteAction::List {
                days,
                limit,
                category,
                tag,
            } => cmd::note::run_list(
                cli.date.as_deref(),
                days,
                limit,
                category.as_deref(),
                tag.as_deref(),
                cli.human,
            ),
            NoteAction::Delete { id } => cmd::note::run_delete(&id, cli.human),
        },
        Commands::Report {
            period,
            month,
            from,
            to,
        } => cmd::report::run(period.as_deref(), month.as_deref(), from, to, cli.human),
        Commands::Export {
            format,
            output,
            r#type,
            from,
            to,
            with_medications,
        } => cmd::export::run_export(
            &format,
            output.as_deref(),
            r#type.as_deref(),
            from,
            to,
            with_medications,
            cli.human,
        ),
        Commands::Import { source, file } => cmd::export::run_import(&source, &file, cli.human),
        Commands::Med { action } => match action {
            MedAction::Add {
                name,
                dose,
                freq,
                route,
                note,
                started,
                schedule,
                timing,
                stock,
                refill_at,
            } => cmd::med::run_add(
                &name,
                dose.as_deref(),
                &freq,
                &route,
                note.as_deref(),
                started,
                schedule.as_deref(),
                timing.as_deref(),
                stock,
                refill_at,
                cli.human,
            ),
            MedAction::Edit {
                name,
                dose,
                freq,
                route,
                note,
                schedule,
                timing,
                stock,
                refill_at,
            } => cmd::med::run_edit(
                &name,
                EditMedicationParams {
                    dose: dose.as_deref(),
                    freq: freq.as_deref(),
                    route: route.as_deref(),
                    note: note.as_deref(),
                    schedule: schedule.as_deref(),
                    timing: timing.as_deref(),
                    stock,
                    refill_at,
                },
                cli.human,
            ),
            MedAction::Take {
                name,
                dose,
                note,
                tags,
            } => cmd::med::run_take(
                &name,
                dose.as_deref(),
                note.as_deref(),
                tags.as_deref(),
                cli.date.as_deref(),
                cli.human,
            ),
            MedAction::Due => cmd::med::run_due(cli.date.as_deref(), cli.human),
            MedAction::List { all } => cmd::med::run_list(all, cli.human),
            MedAction::Stop { name, reason } => {
                cmd::med::run_stop(&name, reason.as_deref(), cli.date.as_deref(), cli.human)
            }
            MedAction::Remove { name, yes } => cmd::med::run_remove(&name, yes, cli.human),
            MedAction::Status { name, last } => {
                cmd::med::run_status(name.as_deref(), last, cli.date.as_deref(), cli.human)
            }
        },
        Commands::Anomaly {
            r#type,
            days,
            threshold,
        } => cmd::anomaly::run(r#type.as_deref(), days, &threshold, cli.human),
        Commands::Context { days, types } => cmd::context::run(days, types.as_deref(), cli.human),
        Commands::Completions { shell } => {
            cli::print_completions(shell);
            Ok(())
        }
    };

    if let Err(e) = result {
        let err = openvital::output::error("", "general_error", &e.to_string());
        eprintln!("{}", serde_json::to_string(&err).unwrap());
        process::exit(1);
    }
}
