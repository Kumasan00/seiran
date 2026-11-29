//! コマンドライン引数の定義と解析

use std::{fmt, path::PathBuf};

use clap::{Args, CommandFactory, Parser, Subcommand, error::ErrorKind};
use tracing_subscriber::EnvFilter;

/// Generate PDF documents from Seiran source files
#[derive(Parser, Debug)]
#[command(version)]
pub(super) struct Cli {
  /// 端末表示とログファイルの設定
  #[command(flatten)]
  pub(super) logging: LogOptions,

  /// 実行するサブコマンド
  #[command(subcommand)]
  pub(super) command: Command,
}

/// 全サブコマンドで共通のログ設定。
#[derive(Args, Debug)]
pub(super) struct LogOptions {
  /// Increase log verbosity (`-v` shows progress, `-vv` adds stage outcomes, timings and internal details, `-vvv` goes down to lines and glyphs); a valid `RUST_LOG` takes precedence
  #[arg(short, long, global = true, action = clap::ArgAction::Count)]
  pub(super) verbose: u8,

  /// Suppress warnings, logs and the success summary on the terminal (error diagnostics and stdout listings are still shown); takes precedence over `RUST_LOG` but does not reduce what `--log-file` records
  #[arg(short, long, global = true)]
  pub(super) quiet: bool,

  /// Record stages, diagnostics and the run result to a new file; an existing path or a write failure is an error
  #[arg(long, global = true, value_name = "PATH")]
  pub(super) log_file: Option<PathBuf>,

  /// Select the events recorded by `--log-file` (for example `seiran_compiler::typeset=trace`); in the file this takes precedence over `RUST_LOG` and `-v`
  #[arg(long, global = true, value_parser = str::parse::<EnvFilter>, value_name = "DIRECTIVES")]
  pub(super) log_filter: Option<EnvFilter>,
}

/// アプリケーションがサポートするサブコマンド
#[derive(Subcommand, Debug)]
pub(super) enum Command {
  /// Generate a PDF from the files listed in the `sources` array of the config file
  Build {
    /// Path to the config file (defaults to `./config/config.toml`; a relative path is resolved against the current directory)
    #[arg(short, long, value_name = "CONFIG", default_value = "./config/config.toml")]
    config_path: PathBuf,
  },
  /// Show the variation axes of a font file
  VariationAxes {
    /// Path to the font file
    #[arg(value_name = "FILE")]
    font_path: PathBuf,
    /// Index of the font within the file (for a TTC file that contains several fonts)
    #[arg(short, long, default_value_t = 0)]
    font_index: u32,
  },
  /// List the font names in a TrueType Collection (TTC) file
  TtcNames {
    /// Path to the TTC file
    #[arg(value_name = "FILE")]
    ttc_file_path: PathBuf,
  },
  /// Show the script and language combinations a font supports
  ScriptLangs {
    /// Path to the font file
    #[arg(value_name = "FILE")]
    font_path: PathBuf,
    /// Index of the font within the file (for a TTC file that contains several fonts)
    #[arg(short, long, default_value_t = 0)]
    font_index: u32,
  },
}

impl fmt::Display for Command {
  /// 実行記録に、既定値を補った入力パスとフォントのインデックスを書く。
  #[expect(
    clippy::unnecessary_debug_formatting,
    reason = "空白を含むパスの境界と改行や非 UTF-8 のバイトを実行記録の 1 行で識別するため"
  )]
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    return match self {
      Command::Build { config_path } => write!(f, "build -c {config_path:?}"),
      Command::VariationAxes {
        font_path,
        font_index,
      } => write!(f, "variation-axes {font_path:?} -f {font_index}"),
      Command::TtcNames { ttc_file_path } => write!(f, "ttc-names {ttc_file_path:?}"),
      Command::ScriptLangs {
        font_path,
        font_index,
      } => write!(f, "script-langs {font_path:?} -f {font_index}"),
    };
  }
}

/// コマンドライン引数を解析する。引数が不正なときは clap が診断を出し、終了コード 2 でプロセスを終える。
pub(super) fn parse_arg() -> Cli {
  let cli = Cli::parse();
  // clap の requires はサブコマンドの前後に分けた global 引数を照合できないので、統合後に調べる。
  if cli.logging.log_filter.is_some() && cli.logging.log_file.is_none() {
    Cli::command()
      .error(ErrorKind::MissingRequiredArgument, "`--log-filter` requires `--log-file <PATH>`")
      .exit();
  }
  return cli;
}

#[cfg(test)]
mod tests {
  use clap::{CommandFactory, Parser, error::ErrorKind};

  use super::Cli;

  #[test]
  fn cli_definition_is_valid() { Cli::command().debug_assert(); }

  #[test]
  fn quiet_and_verbose_are_accepted_without_log_file() {
    let cli = Cli::try_parse_from(["seiran", "-q", "-vv", "build"]).expect("--log-file が無くても -q -vv は受理する");

    assert!(cli.logging.quiet);
    assert_eq!(cli.logging.verbose, 2);
    assert!(cli.logging.log_file.is_none());
  }

  #[test]
  fn file_filter_requires_valid_directives() {
    let invalid = Cli::try_parse_from([
      "seiran",
      "--log-filter",
      "seiran=typo",
      "--log-file",
      "run.log",
      "build",
    ])
    .expect_err("不正な詳細度を拒否する");
    assert_eq!(invalid.kind(), ErrorKind::ValueValidation);
  }

  #[test]
  fn recorded_commands_include_the_selected_input() {
    let cases: &[(&[&str], &str)] = &[
      (&["seiran", "build"], r#"build -c "./config/config.toml""#),
      (&["seiran", "variation-axes", "f.ttf", "-f", "2"], r#"variation-axes "f.ttf" -f 2"#),
      (&["seiran", "ttc-names", "my fonts.ttc"], r#"ttc-names "my fonts.ttc""#),
      (&["seiran", "script-langs", "f.ttf"], r#"script-langs "f.ttf" -f 0"#),
    ];
    for &(args, expected) in cases {
      let cli = Cli::try_parse_from(args).expect("有効な引数");
      assert_eq!(cli.command.to_string(), expected);
    }
  }
}
