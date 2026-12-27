mod text_converter;
use clap::builder::{StringValueParser, TypedValueParser, ValueParser};
use clap::{Arg, ArgMatches, Command};
use opencc_jieba_rs::{
    CustomDictFileSpec as CustomDictFileSpecJieba, CustomDictMode as CustomDictModeJieba,
    DictSlot as DictSlotJieba, OpenCC as OpenccJieba, OpenccConfig as OpenccJiebaConfig,
    TokenizeMode,
};
use opencc_utils::{
    convert_office_document, decode_input, encode_and_write_output, exit_on_error, extract_pdf,
    handle_pdf_with_converter, normalize_line_endings, normalize_with, open_input_file,
    read_convert_input, remove_utf8_bom, should_remove_bom, validate_distinct_input_output,
    validate_input_encoding, validate_input_file, validate_output_encoding, validate_output_path,
    write_output, NormalizationMode, PdfOptions,
};
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, IsTerminal, Read};
use std::path::PathBuf;
use std::sync::OnceLock;
use text_converter::{create_text_converter, TextConverterOptions};

const BLUE: &str = "\x1B[1;34m";
const RESET: &str = "\x1B[0m";

const PROMPT_CONVERT: &str = concat!(
    "\x1B[1;34m",
    "Input text to convert, <ctrl-z> or <ctrl-d> to submit:",
    "\x1B[0m"
);

const PROMPT_SEGMENT: &str = concat!(
    "\x1B[1;34m",
    "Input text to segment, <ctrl-z> or <ctrl-d> to submit:",
    "\x1B[0m"
);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let matches = Command::new("opencc-jieba")
        .about(format!(
            "{}OpenCC Jieba Rust: Command Line Open Chinese Converter{}",
            BLUE, RESET
        ))
        .version(env!("OPENCC_CLI_VERSION"))
        .disable_version_flag(true)
        .arg(
            Arg::new("version")
                .short('v')
                .long("version")
                .action(clap::ArgAction::Version)
                .help("Print version information")
        )
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("convert")
                .about(format!(
                    "{}opencc-jieba convert: Convert Chinese Traditional/Simplified text using OpenCC{}",
                    BLUE, RESET
                ))
                .args(common_args())
                .args(normalization_args())
                .mut_arg("config", |a| a.required(true))
                .arg(
                    Arg::new("quiet")
                        .short('q')
                        .long("quiet")
                        .action(clap::ArgAction::SetTrue)
                        .help("Suppress input encoding detection messages"),
                )
                .args(enc_args(true)),
        )
        .subcommand(
            Command::new("office")
                .about(format!(
                    "{}opencc-jieba office: Convert Office or EPUB documents using OpenCC{}",
                    BLUE, RESET
                ))
                .args(common_args())
                .args(normalization_args())
                .mut_arg("config", |a| a.required(true))
                .arg(
                    Arg::new("format")
                        .short('f')
                        .long("format")
                        .value_name("ext")
                        .help(
                            "Force office document format <ext>: docx, xlsx, pptx, odt, ods, odp, epub",
                        ),
                )
                .arg(
                    Arg::new("keep_font")
                        .short('k')
                        .long("keep-font")
                        .action(clap::ArgAction::SetTrue)
                        .help("Preserve original font styles"),
                )
                .arg(
                    Arg::new("convert_filename")
                        .short('F')
                        .long("convert-filename")
                        .action(clap::ArgAction::SetTrue)
                        .help(
                            "Convert the output filename using the selected OpenCC configuration",
                        ),
                ),
        )
        .subcommand(
            Command::new("segment")
                .about(format!(
                    "{}opencc-jieba segment: Segment Chinese input text into words{}",
                    BLUE, RESET
                ))
                .arg(
                    Arg::new("input")
                        .short('i')
                        .long("input")
                        .value_name("file")
                        .help("Input file to segment")
                        .required(false),
                )
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .value_name("file")
                        .help("Write segmented result to file")
                        .required(false),
                )
                .arg(
                    Arg::new("delimiter")
                        .short('d')
                        .long("delim")
                        .value_name("character")
                        .help("Delimiter character for segmented text (use \" \" for space)")
                        .required(false)
                        .default_value(" "),
                )
                .arg(
                    Arg::new("separator")
                        .short('s')
                        .long("separator")
                        .value_name("character")
                        .help("Separator character for segmented mode=tag (use \" \" for space)")
                        .required(false)
                        .default_value("/"),
                )
                .arg(
                    Arg::new("mode")
                        .short('m')
                        .long("mode")
                        .value_name("mode")
                        .value_parser(["cut", "search", "all", "tag"])
                        .default_value("cut")
                        .help("Segmentation mode: cut | search | all | tag"),
                )
                .arg(
                    Arg::new("no_hmm")
                        .long("no-hmm")
                        .action(clap::ArgAction::SetTrue)
                        .help("Disable HMM for segmentation and tagging"),
                )
                .arg(
                    Arg::new("show-offsets")
                        .long("show-offsets")
                        .action(clap::ArgAction::SetTrue)
                        .conflicts_with_all(["delimiter", "separator"])
                        .help("Output escaped token text and scalar/UTF-8 byte offsets as TSV (cut/search only)"),
                )
                .args(normalization_args())
                .arg(user_dict_arg())
                .args(enc_args(false)),
        )
        .subcommand(
            Command::new("pdf")
                .about("Extract PDF text and convert using Opencc-Jieba")
                // reuse common args: -i/-o/-c/-p
                .args(common_args())
                // PDF input should not use stdin; enforce in handler
                .arg(
                    Arg::new("reflow")
                        .short('r')
                        .long("reflow")
                        .action(clap::ArgAction::SetTrue)
                        .help("Reflow extracted PDF lines into CJK paragraphs"),
                )
                .arg(
                    Arg::new("compact")
                        .short('C')
                        .long("compact")
                        .action(clap::ArgAction::SetTrue)
                        .help("Compact reflow output (remove extra blank lines/spaces)"),
                )
                .arg(
                    Arg::new("header")
                        .short('H')
                        .long("header")
                        .action(clap::ArgAction::SetTrue)
                        .help("Add PDF page headers like: === [Page 3/120] ==="),
                )
                .arg(
                    Arg::new("extract")
                        .short('e')
                        .long("extract")
                        .action(clap::ArgAction::SetTrue)
                        .help("Extract text from PDF document only (default: false)"),
                )
                .arg(
                    Arg::new("ignore-untrusted-text")
                        .long("ignore-untrusted-text")
                        .action(clap::ArgAction::SetTrue)
                        .help("Ignore repeated untrusted PDF text overlays during extraction"),
                )
                .arg(
                    Arg::new("pdfium")
                        .long("pdfium")
                        .value_name("dir")
                        .help("Custom Pdfium native base dir; falls back to default bundled lookup if invalid"),
                )
                .args(normalization_args())
                // 👇 KEY LINE
                .arg_required_else_help(false)
                .mut_arg("config", |a| a.required_unless_present("extract")),
        )
        .get_matches();

    let result = match matches.subcommand() {
        Some(("convert", sub_matches)) => handle_convert(sub_matches),
        Some(("office", sub_matches)) => handle_office(sub_matches),
        Some(("segment", sub_matches)) => handle_segment(sub_matches),
        Some(("pdf", sub_matches)) => handle_pdf(sub_matches),
        _ => unreachable!("Clap ensures only valid subcommands are passed"),
    };

    exit_on_error(result);

    Ok(())
}

fn get_supported_configs() -> &'static str {
    static SUPPORTED: OnceLock<String> = OnceLock::new();
    SUPPORTED.get_or_init(|| {
        let mut s = String::with_capacity(128);
        for (i, cfg) in OpenccJiebaConfig::ALL.iter().enumerate() {
            if i > 0 {
                s.push_str(" | ");
            }
            s.push_str(cfg.as_str());
        }
        s
    })
}

fn config_value_parser() -> ValueParser {
    ValueParser::new(StringValueParser::new().try_map(|s| {
        OpenccJiebaConfig::try_from(s.as_str())
            .map(OpenccJiebaConfig::as_str)
            .map(str::to_owned)
            .map_err(|_| format!("\nSupported configs: {}", get_supported_configs()))
    }))
}

fn user_dict_arg() -> Arg {
    Arg::new("user-dict-file")
        .short('U')
        .long("user-dict-file")
        .value_name("FILE")
        .action(clap::ArgAction::Append)
        .help("Jieba dictionary: word [freq] [tag]. Omitted frequencies are suggested automatically. Repeat -U in loading order.")
}

fn common_args() -> Vec<Arg> {
    vec![
        Arg::new("input")
            .short('i')
            .long("input")
            .value_name("file")
            .help("Input <file> (use stdin if omitted for non-office documents)"),
        Arg::new("output")
            .short('o')
            .long("output")
            .value_name("file")
            .help("Output <file> (use stdout if omitted for non-office documents)"),
        Arg::new("config")
            .short('c')
            .long("config")
            .value_name("config")
            .value_parser(config_value_parser())
            .help(format!(
                "Conversion configuration ({})",
                get_supported_configs()
            )),
        Arg::new("detofu")
            .long("detofu")
            .action(clap::ArgAction::SetTrue)
            .help("Apply DeTofu fallback for CJK Extension B-I characters after conversion"),
        Arg::new("punct")
            .short('p')
            .long("punct")
            .action(clap::ArgAction::SetTrue)
            .help("Enable punctuation conversion"),
        Arg::new("custom-dict")
            .short('D')
            .long("custom-dict")
            .value_name("SLOT:MODE:FILE")
            .action(clap::ArgAction::Append)
            .help(
                "Custom conversion dictionary file, e.g. \
                             HKPhrasesRev:append:my_hk_dict.txt \
                             (slot names are ASCII case-insensitive)",
            ),
        user_dict_arg(),
    ]
}

fn normalization_args() -> Vec<Arg> {
    vec![
        Arg::new("norm-compat")
            .short('n')
            .long("norm-compat")
            .conflicts_with("norm-compat-extended")
            .action(clap::ArgAction::SetTrue)
            .help("Normalize CJK Compatibility Ideographs before processing"),
        Arg::new("norm-compat-extended")
            .short('E')
            .long("norm-compat-extended")
            .action(clap::ArgAction::SetTrue)
            .help("Normalize extended Unicode compatibility forms before processing"),
    ]
}

fn enc_args(convert: bool) -> Vec<Arg> {
    let input = Arg::new("in_enc")
        .long("in-enc")
        .value_name("encoding")
        .global(true);

    let input = if convert {
        input.help(
            "Input encoding: auto, UTF-8, UTF-16LE, UTF-16BE, \
             UTF-32LE, UTF-32BE, GB18030, GBK, GB2312, Big5, \
             Shift-JIS, etc. (default: auto for files, UTF-8 for stdin)",
        )
    } else {
        input.default_value("UTF-8").help(
            "Input encoding: UTF-8, GB18030, GBK, GB2312, \
                 Big5, Shift-JIS, etc.",
        )
    };

    vec![
        input,
        Arg::new("out_enc")
            .long("out-enc")
            .value_name("encoding")
            .default_value("UTF-8")
            .global(true)
            .help(
                "Output encoding: UTF-8, UTF-16LE (Unicode), UTF-16BE, \
                 GB18030, GBK, GB2312, Big5, Shift-JIS, etc. \
                 (UTF-16 output includes BOM)",
            ),
    ]
}

fn handle_convert(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches.get_one::<String>("input");
    let output_file = matches.get_one::<String>("output");
    let config = matches.get_one::<String>("config").unwrap();
    let in_enc = matches.get_one::<String>("in_enc").map(String::as_str);
    let out_enc = matches.get_one::<String>("out_enc").unwrap();
    let punctuation = matches.get_flag("punct");

    validate_output_encoding(out_enc)?;
    if let Some(input) = input_file {
        validate_input_file(input)?;
    }
    if let Some(path) = output_file {
        validate_output_path(path)?;
        if let Some(input) = input_file {
            validate_distinct_input_output(input, path)?;
        }
    }

    let opencc = build_opencc_jieba(matches)?;

    let input_str = read_convert_input(
        input_file.map(String::as_str),
        in_enc,
        matches.get_flag("quiet"),
        PROMPT_CONVERT,
    )?;
    let converter = create_text_converter(
        &opencc,
        TextConverterOptions {
            config,
            punctuation,
            normalization: normalization_mode(matches),
            detofu: matches.get_flag("detofu"),
        },
    );
    let output_str = converter.convert(&input_str);

    let is_console_output = output_file.is_none();

    let final_output = if is_console_output && !output_str.ends_with('\n') {
        format!("{output_str}\n")
    } else {
        output_str
    };

    write_output(output_file.map(std::path::Path::new), |output| {
        encode_and_write_output(&final_output, out_enc, output)
    })?;

    Ok(())
}

fn handle_office(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches
        .get_one::<String>("input")
        .ok_or("❌  Input file is required for office mode")?;

    let output_file = matches.get_one::<String>("output");
    let config = matches.get_one::<String>("config").unwrap();
    let punctuation = matches.get_flag("punct");
    let keep_font = matches.get_flag("keep_font");
    let convert_filename = matches.get_flag("convert_filename");
    let format = matches.get_one::<String>("format").map(String::as_str);

    validate_input_file(input_file)?;
    if let Some(path) = output_file {
        validate_output_path(path)?;
    }
    // let helper = OpenccJieba::new();
    let helper = build_opencc_jieba(matches)?;
    let converter = create_text_converter(
        &helper,
        TextConverterOptions {
            config,
            punctuation,
            normalization: normalization_mode(matches),
            detofu: matches.get_flag("detofu"),
        },
    );
    convert_office_document(
        input_file,
        output_file,
        format,
        keep_font,
        convert_filename,
        |text| converter.convert(text),
    )?;

    Ok(())
}

fn handle_segment(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches.get_one::<String>("input");
    let output_file = matches.get_one::<String>("output");
    let delimiter = matches.get_one::<String>("delimiter").unwrap();
    let separator = matches.get_one::<String>("separator").unwrap();
    let mode = matches.get_one::<String>("mode").unwrap();
    let in_enc = matches.get_one::<String>("in_enc").unwrap();
    let out_enc = matches.get_one::<String>("out_enc").unwrap();
    let hmm = !matches.get_flag("no_hmm");
    let show_offsets = matches.get_flag("show-offsets");
    if show_offsets && !matches!(mode.as_str(), "cut" | "search") {
        return Err("--show-offsets requires --mode cut or search".into());
    }

    validate_input_encoding(in_enc)?;
    validate_output_encoding(out_enc)?;
    if let Some(input) = input_file {
        validate_input_file(input)?;
    }
    if let Some(path) = output_file {
        validate_output_path(path)?;
        if let Some(input) = input_file {
            validate_distinct_input_output(input, path)?;
        }
    }

    let mut opencc = OpenccJieba::new();
    load_user_dict_files(&mut opencc, matches)?;

    let is_console = input_file.is_none();
    let mut input: Box<dyn Read> = match input_file {
        Some(file_name) => Box::new(open_input_file(file_name)?),
        None => {
            if io::stdin().is_terminal() {
                eprintln!("{PROMPT_SEGMENT}");
            }
            Box::new(BufReader::new(io::stdin().lock()))
        }
    };

    let mut buffer = read_input(&mut *input, is_console)?;
    if should_remove_bom(in_enc, out_enc) {
        remove_utf8_bom(&mut buffer);
    }

    let mut input_str = decode_input(&buffer, in_enc)?;

    input_str = normalize_with(
        &input_str,
        normalization_mode(matches),
        |text| opencc.normalize_compat(text),
        |text| opencc.normalize_compat_extended(text),
    )
    .into_owned();

    if is_console {
        input_str = normalize_line_endings(&input_str);
        // Remove trailing submit newline from interactive console input
        input_str = input_str.trim_end_matches('\n').to_string();
    }

    let output_str = if show_offsets {
        let tokenize_mode = if mode == "search" {
            TokenizeMode::Search
        } else {
            TokenizeMode::Default
        };
        let mut out = String::from("word\tstart\tend\tbyte_start\tbyte_end\n");
        for token in opencc.tokenize(&input_str, tokenize_mode, hmm) {
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}",
                token.word.escape_debug(),
                token.start,
                token.end,
                token.byte_start,
                token.byte_end
            )?;
        }
        out
    } else {
        match mode.as_str() {
            "search" => opencc.jieba_cut_for_search(&input_str, hmm).join(delimiter),
            "all" => opencc.jieba_cut_all(&input_str).join(delimiter),
            "tag" => {
                let pairs = opencc.jieba_tag(&input_str, hmm);
                let mut out = String::new();

                for (i, (w, t)) in pairs.into_iter().enumerate() {
                    if i > 0 {
                        out.push_str(delimiter);
                    }
                    out.push_str(&w);
                    out.push_str(separator);
                    out.push_str(&t);
                }

                out
            }
            // _ => opencc.jieba_cut(&input_str, hmm).join(delimiter),
            _ => opencc.jieba_cut_and_join(&input_str, hmm, delimiter),
        }
    };

    let is_console_output = output_file.is_none();

    let final_output = if is_console_output && !output_str.ends_with('\n') {
        format!("{output_str}\n")
    } else {
        output_str
    };

    write_output(output_file.map(std::path::Path::new), |output| {
        encode_and_write_output(&final_output, out_enc, output)
    })?;

    Ok(())
}

fn read_input(input: &mut dyn Read, is_console: bool) -> io::Result<Vec<u8>> {
    if is_console {
        let mut reader = BufReader::new(input);
        let mut text = String::new();
        let mut line = String::new();

        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            text.push_str(&line);
        }

        Ok(text.into_bytes())
    } else {
        let mut buffer = Vec::new();
        input.read_to_end(&mut buffer)?;
        Ok(buffer)
    }
}

fn handle_pdf(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches
        .get_one::<String>("input")
        .ok_or("❌  Input PDF is required for pdf mode (-i/--input)")?;

    let output_file = matches.get_one::<String>("output");
    let punctuation = matches.get_flag("punct");
    let reflow = matches.get_flag("reflow");
    let compact = matches.get_flag("compact");
    let header = matches.get_flag("header");
    let extract_only = matches.get_flag("extract");
    let pdfium_dir = matches.get_one::<String>("pdfium");
    let ignore_untrusted_pdf_text = matches.get_flag("ignore-untrusted-text");
    let config = if extract_only {
        None
    } else {
        Some(
            matches
                .get_one::<String>("config")
                .ok_or("❌  --config is required unless --extract is used")?
                .as_str(),
        )
    };

    validate_input_file(input_file)?;
    if let Some(path) = output_file {
        validate_output_path(path)?;
    }
    let options = PdfOptions {
        input_file,
        output_file,
        reflow,
        compact,
        header,
        ignore_untrusted_pdf_text,
        pdfium_dir,
    };

    if extract_only {
        return extract_pdf(options);
    }

    // let helper = OpenccJieba::new();
    let helper = build_opencc_jieba(matches)?;
    let converter = create_text_converter(
        &helper,
        TextConverterOptions {
            config: config.expect("config validated outside extract-only mode"),
            punctuation,
            normalization: normalization_mode(matches),
            detofu: matches.get_flag("detofu"),
        },
    );

    handle_pdf_with_converter(options, |text| converter.convert(text))
}
fn normalization_mode(matches: &ArgMatches) -> NormalizationMode {
    NormalizationMode::from_flags(
        matches.get_flag("norm-compat"),
        matches.get_flag("norm-compat-extended"),
    )
}

/// Loads all repeatable `-U/--user-dict-file` arguments into the current
/// Jieba tokenizer in command-line order.
fn load_user_dict_files(
    opencc: &mut OpenccJieba,
    matches: &ArgMatches,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(paths) = matches.get_many::<String>("user-dict-file") {
        for path in paths {
            opencc
                .load_user_dict(path)
                .map_err(|err| format!("failed to load -U dictionary '{path}': {err}"))?;
        }
    }

    Ok(())
}

/// Builds the converter used by the `convert`, `office`, and `pdf` subcommands.
///
/// Repeatable `-U/--user-dict-file` arguments are loaded into Jieba first.
/// Repeatable `-D/--custom-dict` specifications are then parsed and applied to
/// the OpenCC conversion dictionary in command-line order.
///
/// Jieba user dictionaries affect tokenization only. Custom OpenCC dictionaries
/// affect conversion mappings only.
fn build_opencc_jieba(matches: &ArgMatches) -> Result<OpenccJieba, Box<dyn std::error::Error>> {
    let mut opencc = OpenccJieba::new();

    load_user_dict_files(&mut opencc, matches)?;

    if let Some(values) = matches.get_many::<String>("custom-dict") {
        let specs = values
            .map(|value| parse_custom_dict_spec(value))
            .collect::<Result<Vec<_>, _>>()?;

        opencc.load_custom_dict_files(&specs)?;
    }

    Ok(opencc)
}

fn parse_custom_dict_spec(
    arg: &str,
) -> Result<CustomDictFileSpecJieba<PathBuf>, Box<dyn std::error::Error>> {
    let mut parts = arg.splitn(3, ':');

    let slot = parts.next().ok_or("Missing custom dict slot")?;
    let mode = parts.next().ok_or("Missing custom dict mode")?;
    let file = parts.next().ok_or("Missing custom dict file")?;
    let file = file.trim();
    if file.is_empty() {
        return Err("Custom dictionary path cannot be empty".into());
    }

    let slot = DictSlotJieba::from_name_ignore_ascii_case(slot.trim())
        .ok_or_else(|| format!("Unknown custom dictionary slot: {slot}"))?;

    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "append" => CustomDictModeJieba::Append,
        "override" => CustomDictModeJieba::Override,
        other => return Err(format!("Unknown custom dict mode: {other}").into()),
    };

    Ok(CustomDictFileSpecJieba {
        slot,
        files: vec![PathBuf::from(file)],
        mode,
    })
}
