//! 確定レイアウトの golden スナップショット回帰テスト
//!
//! fixture を組版した決定的テキストを insta のスナップショット `tests/golden/<fixture>.snap` と比較する。
//! 候補のレビューと承認の手順と検証手段の選択（layout dump golden と
//! PDF バイト比較の使い分け）は `.claude/skills/verify-typesetting/SKILL.md` が規定し、
//! 本モジュール内部のテスト分類はこの doc が正典。
//!
//! 入力は例外なく [`crate::compiler::test_support::TestProject`] が組み立て、production と同じ
//! `input::load` → frontend → semantics → typeset を通る。
//!
//! # テストの分類
//!
//! golden ファイル（`tests/golden/<fixture>.snap`）と実際に比較するのは主入口
//! [`layout_dumps_match_golden`]（`tests/text/` 直下の [`NON_GOLDEN_FIXTURES`] 以外の全 fixture の回帰）だけである。これは公開 facade
//! `compile()` → `compiler::dump::dump_publication`（`publication::Publication` の決定的テキスト
//! ダンプ）を通す。ダンプは確定座標のテキスト表現であり krilla の描画は含まないが、`Publication` の
//! メタデータ・リンク・しおりまで含むため `dump_pages`（`typeset::dump` が所有）よりカバー範囲が広い。
//!
//! 残りのテストは golden ファイルの中身を一切読み書きせず、`Publication` へ変換すると失われる情報
//! （anchor・索引語のページ帰属・脚注 fragment の繰越と番号・`PlacedBlock` の幾何）を見るため
//! `TestProject::layout` を使うか、`Publication` のグリフ列を直接見る。
//!
//! - **2 つの `typeset::Page` ダンプをテスト内で直接比較**（`assert_eq!` / `assert_ne!`）:
//!   [`index_marks_are_invisible_to_layout`]・style 差分 2 種
//!   [`layout_dump_changes_with_line_height`] / [`layout_dump_changes_with_punctuation_spacing`]・
//!   [`blank_code_line_keeps_a_full_line_height`]・
//!   [`horizontal_space_closes_the_preceding_paragraph`]・
//!   [`text_alignment_leaves_kind_specific_alignment_untouched`]（本文の揃えを変えた組版と既定の組版の水平位置）・
//!   寄せ環境 3 種 [`flush_environment_matches_text_alignment_of_the_same_direction`] /
//!   [`nested_flush_environment_uses_innermost_direction_and_reverts_after_it`] /
//!   [`empty_flush_environment_adds_no_vertical_space`]（寄せ環境で包んだ組版と、包まない・`[text].alignment` を変えた組版）
//! - **`Line` へ直接アサート（行末の句読点のぶら下げ）**:
//!   [`hanging_punctuation_hangs_a_comma_that_alone_overflows`] 以下の `hanging_punctuation_*` /
//!   `hanging_last_line_is_not_stretched` / `hanging_comma_*`（共通ヘルパ [`hanging_project`] / [`body_lines`] /
//!   [`line_runs`] 経由。ぶら下げ量・句読点の位置・リンク矩形・文字列と cluster・警告の有無を固定する）
//! - **`Line` へ直接アサート（和文の行調整の順位）**:
//!   [`full_stop_aki_survives_while_comma_aki_absorbs_the_overflow`] /
//!   [`adjustment_is_the_same_across_bold_color_and_link_boundaries`] /
//!   [`link_rect_follows_the_prioritized_adjustment`] / [`line_starting_with_an_open_bracket_has_no_leading_aki`]
//!   （共通ヘルパ [`narrow_project`] / [`body_lines`] / [`line_runs`] 経由。句点後と読点後のアキ・境界をまたぐ座標・リンク矩形・
//!   行頭括弧を固定する）
//! - **`Line` へ直接アサート（全角空白のアキ）**: `ideographic_space_*` /
//!   [`question_mark_inside_a_sentence_gets_no_aki`] / [`trailing_ideographic_space_leaves_no_width`] /
//!   [`space_before_a_styled_comma_does_not_send_the_comma_to_the_line_start`] /
//!   [`space_before_a_styled_letter_still_breaks`]（`gap_before` / `line_gaps` / [`body_lines`] /
//!   [`body_line_edges`] / [`wrapped_line_texts`] 経由。区切り約物の後ろの 1em・隣の約物アキの吸収・装飾境界・
//!   行端と段落端で消えること・空白の後ろの装飾付きの読点を行頭へ送らないこと・アキ調整を切った文書と結合文字付きでは
//!   字のままを固定する）
//! - **`Line` へ直接アサート（行頭の始め括弧の前アキ）**: [`open_bracket_at_line_start_is_flush_by_default`] /
//!   [`paragraph_start_half_adds_half_em_after_the_indent`] /
//!   [`paragraph_start_half_does_not_move_lines_that_start_with_a_letter`] /
//!   [`line_start_key_covers_wrapped_and_forced_line_starts`] / [`line_start_lead_uses_the_bracket_font_size`] /
//!   [`justified_lines_with_a_lead_still_fill_the_width`] /
//!   [`bracket_after_a_wrapped_ideographic_space_gets_only_the_line_start_lead`] /
//!   [`left_aligned_wrap_applies_the_line_start_lead`] /
//!   [`line_start_bracket_inside_a_link_keeps_the_lead_and_the_rect`] / [`heading_brackets_ignore_the_line_start_keys`]
//!   （共通ヘルパ [`bracket_project`] / [`first_glyph_dx`] 経由。段落先頭・折返し後・明示改行後の前アキ・字下げとの合成・
//!   文字サイズ・両端揃えと左揃え・リンク矩形・見出しへ効かないことを固定する）
//! - **`Page` / `PlacedBlock` へ直接アサート**（ダンプ関数は通らない）:
//!   [`keep_with_next_prevents_heading_orphan_end_to_end`]・
//!   [`index_group_heading_never_ends_a_column`]・
//!   脚注ページ単位採番 2 種 [`per_page_footnote_numbering_restarts_on_each_page`] /
//!   [`continuous_footnote_numbering_runs_through_pages`]（共通ヘルパ [`footnote_numbers_per_page`]
//!   経由）・[`index_entries_follow_the_page_the_content_lands_on`]・
//!   [`footnote_links_follow_the_page_the_line_lands_on`]・
//!   [`long_footnote_splits_across_pages_without_overlapping_body`]・
//!   脚注マークの書体 2 種 [`footnote_markers_use_serif_by_default`] / [`footnote_markers_follow_marker_typeface`]
//!   （共通ヘルパ [`footnote_first_line_runs`] 経由）・
//!   [`figure_images_resolve_to_expected_display_sizes`]・
//!   [`figure_image_without_size_fits_two_column_width_not_text_width`]・
//!   字下げの中のブロック要素 6 種 [`full_width_table_and_image_fill_the_indented_width`] /
//!   [`ratio_column_in_a_list_resolves_against_the_indented_width`] /
//!   [`full_width_table_in_a_quote_fills_the_indented_column_in_two_columns`] /
//!   [`image_without_size_in_exhausted_indents_takes_the_column_width`]（共通ヘルパ [`table_widths`] /
//!   [`image_extents`] 経由）/ [`blocks_in_a_list_line_up_with_the_paragraphs_of_the_item`] /
//!   [`display_math_in_a_list_aligns_and_numbers_within_the_indented_width`]（共通ヘルパ [`narrow_pages`] 経由。
//!   画像は golden に入れられないので、引用・リストの中の画像の位置と幅はここで固定する）・
//!   [`ratio_column_resolves_against_the_column_width_in_two_columns`]（2 段組みの `Ratio` 列は本文幅ではなく段幅を基準にする）・
//!   [`table_cell_boxes_stay_inside_their_row`]（表のセルの箱が分数・根号の部品と折り返した続き行まで行帯に収まり、
//!   行どうしが重ならない）・セルの折り返し 2 種 [`flex_table_fills_the_column_width`] /
//!   [`wrapped_table_rows_move_whole_with_the_wrapped_head`]（共通ヘルパ [`page_table_rows`] / [`table_row_text`]
//!   経由）・[`row_span_groups_move_whole_and_repeat_in_the_head`]（行結合でつながる行が 1 単位で改ページし、結合した
//!   ヘッダが 1 つの集まりで再掲される）・
//!   表セルの脚注 4 種 [`table_cell_footnotes_land_once_in_source_order`] /
//!   [`repeated_head_marker_links_to_the_first_head_footnote_body`] /
//!   [`index_in_table_footnote_body_lands_on_the_footnote_page`] /
//!   [`per_page_numbering_counts_table_cell_footnotes`]（共通ヘルパ [`pages_where`] / [`footnote_numbers_per_page`] 経由）・
//!   [`front_matter_adds_no_blank_pages`]（前付けの構成ごとの総ページ数）・
//!   段落境界の回帰 [`horizontal_spaces_join_the_following_paragraph`] /
//!   [`empty_noindent_paragraph_keeps_its_spacing`] / [`index_only_paragraph_keeps_its_marker`] /
//!   [`zero_title_gaps_join_metadata_in_one_paragraph`]
//! - **柱の章・節名**（`Page` のヘッダーの字。各ページの最初のブロックが属する章・節を出し、繰越脚注だけのページは
//!   呼出元の節・本文外（索引・書誌・前付け）のページは章・節名が空・題目が空で地の文字が空白だけの枠は何も組まず、
//!   枠がすべて空ならヘッダーの行も区切り線も描かない・本文の無い文書も 1 ページ組める）:
//!   [`running_heads_follow_the_first_block_of_each_page`] / [`running_heads_before_any_heading_are_empty`] /
//!   [`section_format_without_number_still_updates_the_heads`] / [`heading_moved_by_keep_with_next_shows_on_the_next_page`] /
//!   [`continued_table_keeps_the_section_it_started_in`] / [`second_column_heading_does_not_switch_the_page`] /
//!   [`footnote_only_page_uses_the_call_section`] / [`footnote_only_page_with_per_page_numbering_uses_the_call_section`] /
//!   [`index_pages_have_no_heads`] / [`bibliography_pages_have_no_heads`] / [`front_matter_pages_have_no_heads`] /
//!   [`blank_slot_with_absent_heading_draws_nothing`] / [`empty_body_with_running_content_compiles`]
//!   （共通ヘルパ [`header_text`]・[`running_headers_of`]・[`footnote_only_headers`] 経由）
//! - **`Publication` のグリフ列へ直接アサート**（`compile` を通す。グリフ範囲はダンプに出ない）:
//!   クラスタ範囲がテキストを過不足なく覆うことの検査 3 種 [`glyph_ranges_tile_text_with_combining_marks`] /
//!   [`glyph_ranges_tile_text_in_right_to_left_runs`] / [`glyph_ranges_tile_text_in_japanese_clusters`]
//!   （共通ヘルパ [`assert_ranges_tile_text`] 経由）
//! - **区切り括弧の伸縮**（フォントサイズを変えず MATH の size variant / glyph assembly で縦にだけ伸ばし、インクの縦中央を
//!   数式軸へ）: [`delimiters_center_on_the_math_axis_at_the_body_font_size`] /
//!   [`delimiters_cover_the_grid_and_stay_inside_the_block`] / [`tall_delimiters_grow_only_vertically`] /
//!   [`assembled_delimiter_is_one_character_of_text`] /
//!   [`assembled_delimiter_parts_stack_bottom_to_top_with_the_width_on_the_last_part`]（共通ヘルパ [`measure_delimited_block`]・[`stix_run_ink`] 経由）
//! - **数式内の行列・場合分け**（グリッドの縦中央を数式軸に載せた閉じた 1 アトム）:
//!   [`embedded_matrix_centers_on_the_math_axis_beside_its_left_side`] /
//!   [`embedded_matrix_delimiters_match_the_standalone_block`] / [`embedded_matrix_in_a_subscript_takes_the_script_size`]
//! - **数式内の文章**（`\text`。本文の水平リストを自然幅で閉じた箱に並べる）:
//!   [`prose_keeps_spaces_at_their_natural_width`] / [`prose_puts_ja_latin_aki_by_punctuation_spacing`] /
//!   [`prose_in_a_subscript_takes_the_script_size_in_the_body_font`] / [`prose_edge_punctuation_gets_the_aki_next_to_math`] /
//!   [`prose_edge_punctuation_meets_body_punctuation_like_inside_a_run`] / [`display_prose_edge_punctuation_gets_the_aki_next_to_math`]
//! - **約物アキの run をまたぐ境界**（数式・欧文・別スタイル・マーカーとの間。行端で落ちる。共通ヘルパ [`line_gaps`] 経由）:
//!   [`punctuation_next_to_inline_math_gets_the_same_aki_as_next_to_kanji`] /
//!   [`punctuation_aki_stays_off_without_punctuation_spacing`] /
//!   [`punctuation_next_to_latin_text_and_other_styles_gets_the_aki`] /
//!   [`consecutive_punctuation_across_runs_collapses_like_inside_a_run`] / [`space_after_punctuation_absorbs_the_aki`] /
//!   [`index_mark_between_punctuation_and_math_keeps_the_aki`] / [`footnote_marker_after_punctuation_takes_the_aki`] /
//!   [`punctuation_aki_at_a_run_boundary_vanishes_at_line_edges`] /
//!   [`latin_closing_punctuation_after_a_run_boundary_never_starts_a_line`]
//! - **和欧文間アキの run をまたぐ境界**（文字色・書体指定・入れ子・空白・マーカー。箱と数式は対象外。共通ヘルパ [`line_gaps`] 経由）:
//!   [`ja_latin_aki_across_color_and_bold_matches_plain_text`] /
//!   [`ja_latin_aki_is_resolved_once_through_nested_and_adjacent_styles`] /
//!   [`ja_latin_aki_stays_off_without_punctuation_spacing`] / [`ja_latin_aki_skips_code_and_math_boundaries`] /
//!   [`ja_latin_aki_respects_spaces_markers_and_line_edges`] /
//!   [`color_only_keeps_positions_and_line_breaks`]（色だけの差で各行のグリフ列の位置と改行位置が変わらない。[`line_run_layout`] 経由）
//! - **数式のスクリプト段**: [`script_levels_use_math_scale_down_and_ssty_glyphs`]（縮小率は MATH、字形は `ssty`）
//! - **数式のスクリプト配置**（MATH 定数とインクからのシフト量・上下付きの列・スクリプト後のアキ）:
//!   [`superscript_on_a_short_base_sits_at_the_font_shift`] / [`subscript_on_a_short_base_sits_at_the_font_shift`] /
//!   [`tall_base_pushes_the_superscript_up`] / [`stacked_scripts_differ_by_the_italic_correction_in_either_order`] /
//!   [`space_after_script_follows_the_scripts`] / [`script_in_a_non_math_font_is_placed_by_its_ink`]
//! - **数式のスクリプトの横位置**（イタリック補正・math kern）:
//!   送り幅への補正 [`slanted_glyph_before_an_operator_gets_its_italic_correction`] /
//!   [`italic_correction_is_added_only_before_an_upright_glyph`] / [`glyph_without_italic_correction_keeps_its_advance`] /
//!   [`operator_keeps_its_advance_despite_its_italic_correction`] /
//!   [`script_content_gets_italic_correction_through_the_atom_path`] /
//!   結合文字付きの補正（結合文字の後ろへ入り、次の字を直立扱いにしない）[`italic_correction_goes_after_the_combining_mark`] /
//!   [`italic_correction_goes_after_the_combining_mark_before_an_upright_glyph`] /
//!   [`combining_mark_does_not_make_the_next_glyph_upright`]・
//!   スクリプトの位置 [`subscript_on_a_slanted_base_sits_at_its_advance`] /
//!   [`large_operator_pulls_its_subscript_back_by_the_italic_correction`] /
//!   [`scripts_on_an_upright_base_share_a_column`] / [`scripts_on_an_empty_base_share_a_column`] /
//!   [`scripts_on_a_non_math_base_share_a_column`] / [`base_ending_with_scripts_takes_no_italic_correction`] /
//!   [`base_ending_with_a_slanted_script_takes_no_italic_correction`] /
//!   [`cursor_after_scripts_follows_the_farther_script`]・
//!   結合文字付きの基底（共通ヘルパ [`script_offset`] 経由）[`combining_mark_keeps_its_place_on_a_scripted_base`] /
//!   [`superscript_on_a_base_with_a_combining_mark_sits_as_on_the_bare_char`] /
//!   [`subscript_on_a_base_with_a_combining_mark_sits_as_on_the_bare_char`] /
//!   [`subscript_on_a_base_with_a_combining_mark_takes_the_math_kern_of_the_base_char`] /
//!   [`subscript_on_a_calligraphic_letter_sits_as_on_the_script_letter`]・
//!   math kern [`subscript_cuts_in_under_a_base_with_a_bottom_right_kern`] /
//!   [`superscript_moves_by_the_top_right_kern_of_the_base`] / [`subscript_kern_uses_the_top_left_table_of_the_script_glyph`]・
//!   math kern は 1 字の基底だけ（グループは補正を引き継ぐ）[`multi_char_group_base_keeps_the_correction_without_the_math_kern`] /
//!   [`multi_char_group_base_places_its_superscript_without_the_math_kern`] /
//!   [`single_char_group_base_places_scripts_as_the_bare_char`] /
//!   [`multi_node_group_keeps_the_correction_without_the_math_kern`]・
//!   補正の高さ（端のグリフ 1 つの符号付きのインク）[`subscript_kern_is_measured_at_the_first_glyph_of_the_subscript`] /
//!   [`superscript_kern_is_measured_at_the_glyph_of_the_base_char`] /
//!   [`superscript_kern_is_measured_at_the_ink_bottom_above_the_baseline`] /
//!   [`display_operator_scripts_take_the_math_kern_from_the_operator_baseline`] /
//!   [`assembled_operator_scripts_take_the_math_kern_from_the_last_part_baseline`]（MATH を書き換えた STIX、[`stix_with_math_kerns`] 経由）
//! - **数式の直接入力の記号**（記号コマンドと同じクラスで組み、記号と前後の字の位置がコマンドと同じ）:
//!   [`direct_symbols_sit_as_their_symbol_commands`] /
//!   [`decomposed_not_equal_sits_as_the_neq_symbol`]（`=` と U+0338 の分解形は `\neq` と同じ位置）
//! - **分数**（MATH の `Fraction*` 定数とインクからのシフト量・数式軸上の横罫・段の遷移・左右のアキ）:
//!   [`inline_fraction_stacks_script_size_parts_around_a_rule_on_the_math_axis`] /
//!   [`display_fraction_uses_display_style_constants_and_text_size_parts`] /
//!   [`fraction_in_a_display_superscript_uses_text_constants_at_script_size`] /
//!   [`nested_fraction_draws_a_thinner_inner_rule`] / [`adjacent_fraction_rules_do_not_touch`] /
//!   [`superscript_in_a_denominator_uses_the_cramped_shift`] / [`fraction_rule_is_painted_as_a_filled_rect`] /
//!   [`empty_fraction_compiles_with_a_zero_width_rule`]（共通ヘルパ [`first_line_parts`]・[`display_parts`]・[`collect_rules`] 経由）
//! - **二項係数**（横罫の無い積みの `Stack*` 定数とインクからのシフト量・段の遷移・伸縮丸括弧の覆いと数式軸・伸縮括弧と
//!   同じアキ・入れ子・空引数）: [`inline_binomial_stacks_script_size_parts_without_a_rule`] /
//!   [`display_binomial_uses_display_stack_constants_and_text_size_parts`] /
//!   [`binomial_parens_cover_the_stack_and_center_on_the_math_axis`] / [`long_top_part_centers_the_bottom_part`] /
//!   [`binomial_takes_the_spacing_of_a_fence`] / [`binomial_in_a_superscript_is_set_at_the_script_size`] /
//!   [`superscript_on_a_binomial_starts_after_the_close_paren`] /
//!   [`nested_binomial_parts_keep_the_gap_and_the_outer_parens_cover_them`] /
//!   [`empty_binomial_compiles_with_the_parens_around_the_padding`]（共通ヘルパ [`expected_stack_shifts`] 経由）
//! - **伸縮字形の高さの上限**（中身が数式軸から上へずれる入れ子でも字形の数が深さに線形）:
//!   [`nested_stretched_fences_grow_linearly_with_depth`] / [`toc_entry_with_nested_binomials_grows_linearly_with_depth`]
//!   （共通ヘルパ [`short_page_glyph_count`]・[`assert_grows_linearly`] 経由）
//! - **根号**（根号記号の伸縮・横線・ギャップの調整・指数の kern と高さ）:
//!   [`radical_vinculum_continues_the_top_of_the_surd_over_the_radicand`] /
//!   [`tall_radicand_stretches_the_surd_to_cover_it`] / [`display_radical_uses_the_display_gap`] /
//!   [`narrow_degree_sits_right_above_the_surd`] / [`wide_degree_pushes_the_surd_right_by_the_kerns`] /
//!   [`degree_bottom_rises_by_the_percent_of_the_radical_height`] / [`empty_radical_compiles_with_a_zero_width_vinculum`] /
//!   [`short_radical_in_a_script_takes_the_glyph_of_a_bare_surd`] / [`tall_radicand_in_a_script_still_stretches_the_surd`]
//! - **アクセント**（取付点による横位置・`AccentBaseHeight` による高さ・`flac`・スクリプトとの併用・1 グリフの基底の
//!   ドット無しの字形（`dtls`）と style.toml / オプションでの切り替え）:
//!   [`accent_aligns_its_attachment_with_the_attachment_of_a_single_glyph_base`] /
//!   [`base_without_an_attachment_takes_half_of_its_advance`] / [`accent_on_a_compound_base_centers_on_its_advance`] /
//!   [`accent_over_a_base_taller_than_accent_base_height_rises_by_the_excess`] /
//!   [`nested_accent_rises_over_the_inner_accent`] / [`accent_does_not_widen_its_base`] /
//!   [`superscript_clears_the_accent`] / [`scripts_on_an_accent_start_at_the_base_advance`] /
//!   [`accent_in_a_script_is_set_at_the_script_size`] / [`empty_accent_compiles`] /
//!   [`accent_over_a_base_taller_than_the_flattened_height_uses_the_flattened_glyph`] /
//!   [`mark_without_an_attachment_centers_its_ink_on_the_base_attachment`] /
//!   [`accent_over_i_and_j_sits_on_the_dotless_glyph_at_the_baseline`] /
//!   [`accent_over_a_dotless_base_aligns_with_the_dotless_attachment`] /
//!   [`dotless_glyph_follows_the_math_variant_and_the_script_level`] / [`accent_dotless_false_keeps_the_dotted_glyph`] /
//!   [`dotless_option_overrides_the_style_default`] /
//!   [`dotless_option_on_a_base_without_a_dotless_glyph_changes_nothing`] /
//!   [`i_and_j_outside_a_single_glyph_base_keep_their_dots`] / [`nested_accent_makes_only_the_inner_base_dotless`]
//!   （共通ヘルパ [`expected_attachment`]・[`first_line_runs_with_accent_dotless`]・[`glyph_layout`] 経由）
//! - **大型演算子と演算子名**（display 段で `DisplayOperatorMinHeight` 以上の字形へ伸ばして数式軸に合わせる・limits を取る
//!   演算子と演算子名の範囲を上下に積む・演算子名は拡大しない・text 段は不変）:
//!   [`display_large_operator_grows_past_the_text_glyph_and_centers_on_the_math_axis`] /
//!   [`inline_large_operator_keeps_the_text_glyph_on_the_baseline`] /
//!   [`display_integral_pulls_its_subscript_back_by_the_display_glyph_correction`] /
//!   [`display_sum_stacks_its_limits_centered_above_and_below`] /
//!   [`wide_lower_limit_widens_the_operator_and_pushes_the_next_atom`] /
//!   [`empty_limits_take_no_width_beyond_the_operator`] / [`inline_sum_keeps_its_limits_at_the_shoulder`] /
//!   [`display_lim_stacks_its_limit_centered_below_without_growing`] / [`inline_lim_keeps_its_limit_at_the_subscript`] /
//!   [`sin_is_upright_and_takes_a_thin_space_before_its_argument`] / [`display_sin_keeps_its_scripts_at_the_shoulder`] /
//!   [`display_limsup_centers_its_limit_under_both_words`] /
//!   演算子名の最後の字の補正（語の送り幅に入れ、配置では 0。最後の字に補正を持たせた STIX、
//!   [`stix_with_italics_corrections`] 経由）[`operator_name_keeps_the_correction_of_its_last_letter_inside_its_width`] /
//!   [`display_operator_name_centers_its_limits_without_shifting_by_the_correction`]・
//!   演算子名には最後の字の math kern も効かせない（補正と kern を持たせた STIX、[`stix_with_corrections_and_kerns`] 経由。
//!   同じ字形 1 字の基底が対照）[`operator_name_places_its_scripts_at_its_end_without_the_last_letter_kern`] /
//!   [`single_upright_letter_base_takes_its_correction_and_kerns`]
//! - **広幅アクセント**（横方向の size variant / glyph assembly で基底の送り幅を覆う・元の字形のままなら `\hat` と同じ字形・
//!   配置はアクセントと同じ規則）: [`wide_accent_covers_the_base_with_the_smallest_horizontal_variant`] /
//!   [`longer_base_stretches_the_arrow_only_horizontally`] / [`very_long_arrow_is_assembled_as_one_character`] /
//!   [`widest_hat_falls_back_to_the_largest_variant`] / [`wide_accent_does_not_widen_its_base`] /
//!   [`narrow_base_keeps_the_fixed_accent_glyph_with_flac`] / [`wide_accent_over_a_tall_base_rises_by_the_excess`] /
//!   [`superscript_clears_the_wide_accent`] / [`wide_accent_in_a_script_is_set_at_the_script_size`] /
//!   [`empty_wide_accents_compile`]（共通ヘルパ [`stix_horizontal_variants`]・[`base_span`] 経由）
//! - **上線・下線**（MATH の `Overbar*` / `Underbar*` で引く罫・インクから測るギャップ・箱にだけ入る余白・基底の送り幅）:
//!   [`overline_sits_the_vertical_gap_above_the_base_ink`] / [`underline_sits_the_vertical_gap_below_the_base_ink`] /
//!   [`bars_reserve_the_extra_ascender_and_descender`] / [`nested_overline_measures_the_gap_from_the_inner_rule`] /
//!   [`accent_over_an_overline_rises_over_the_rule`] / [`overline_spans_a_compound_base`] /
//!   [`bars_do_not_widen_their_base`] / [`superscript_clears_the_overline`] /
//!   [`empty_bars_compile_with_zero_width_rules`]（共通ヘルパ [`first_line_parts`]・[`first_line_box_extent`] 経由）
//! - **伸縮括弧**（`\paren` 等。中身のインクを数式軸を中心に覆う高さへ縦にだけ伸ばし、インクの縦中央を数式軸へ・
//!   中身との間にアキなし・スクリプトの段の大きさ・伸ばさないときは段の `ssty` の字形・中間の区切り `\given` は
//!   最も内側の括弧に合わせて伸び、前後は `\mid` と同じアキ・伸ばさないときは裸の `|` の字形）:
//!   [`fence_covers_a_fraction_and_centers_on_the_math_axis`] / [`display_fence_grows_past_the_natural_delimiter`] /
//!   [`short_fence_body_keeps_the_natural_delimiter`] / [`fence_body_sits_between_the_delimiters_without_gaps`] /
//!   [`fence_in_a_superscript_is_set_at_the_script_size`] / [`nested_fence_is_at_least_as_tall_as_the_inner_fence`] /
//!   [`empty_fence_compiles_with_the_delimiters_side_by_side`] /
//!   [`short_fence_in_a_script_takes_the_glyphs_of_bare_delimiters`] /
//!   [`tall_fence_in_a_script_still_stretches_to_cover_the_body`]・
//!   中間の区切り [`fence_divider_covers_the_body_and_centers_on_the_math_axis`] /
//!   [`two_dividers_in_one_fence_stretch_alike`] / [`nested_divider_stretches_to_its_innermost_fence`] /
//!   [`short_divider_takes_the_spacing_of_mid_and_the_glyph_of_bare_bar`]（共通ヘルパ [`fence_pair`]・[`fence_dividers`]・
//!   [`glyph_ids`] 経由）
//! - **数式の明示アキ**（閉じた箱の幅は末尾の明示アキを含む送り幅で、負のアキはセルを縮める）:
//!   [`trailing_explicit_space_in_an_aligned_cell_changes_the_cell_width`] /
//!   [`trailing_negative_space_narrows_a_cases_column`] / [`cell_of_only_a_negative_space_does_not_move_the_other_cells`] /
//!   [`trailing_negative_space_in_an_inline_superscript_pulls_the_next_atom_back`] /
//!   [`trailing_negative_space_in_a_fence_body_pulls_the_next_atom_back`]（共通ヘルパ [`runs_top_down`] 経由）
//! - **数式の色**（外側の `\color` の色で字・罫・伸縮括弧・根号記号・アクセント記号を塗る）:
//!   [`colored_inline_math_paints_glyphs_and_rules_in_the_color`]
//! - **テストヘルパが入力読込を迂回していないことの検査**:
//!   [`layout_helper_reports_cross_input_layout_validation`]
//! - **承認済みのスナップショットと比較する fixture の突き合わせ**（fixture の削除・改名・除外リストの古い名前）:
//!   [`golden_snapshots_match_the_compared_fixtures`]
//!
//! # カバレッジの注意
//!
//! 前付け（タイトルページ / 目次）・running content（ヘッダ / フッタ）・段組み・句読点のぶら下げ・行頭の始め括弧の二分は
//! 既定 config では無効で、fixture 名ごとの差分（`test_support` の `golden_fixture`）が有効化する
//! （例: `toc` / `title_page` / `running_heads` / `footnote_columns` / `hanging_punctuation` / `open_bracket_half`）。これらの経路を触ったら、該当 fixture が
//! その機能を実際に通していることを確認する。
//!
//! # 新機能に golden テストを足す
//!
//! 1. `tests/text/<name>.sei` に機能を exercise する入力を追加する（直下に置けば golden の対象。比較しないなら
//!    理由を添えて [`NON_GOLDEN_FIXTURES`] へ。外部ファイルにレイアウトが依存する入力は対象外）
//! 2. 機能が既定で無効なら `test_support` の fixture 差分（style / config）に有効化を追記する
//!    （config 差分は生 TOML の 1 系統だけ）
//! 3. `cargo insta test -p seiran-compiler` で候補を作り、`cargo insta review` で内容を確認して承認し、コミットする

use std::{collections::BTreeSet, ffi::OsStr, fs, iter, ops::Range, path::Path};

use harfrust::Font;
use insta::{Settings, assert_snapshot, glob};
use read_fonts::{
  FontRef, TableProvider,
  tables::math::{MathConstant, MathKernCorner, StretchAxis},
  types::GlyphId,
};

use crate::{
  color::Color,
  compiler::{
    dump,
    test_support::{self, FIGURE_IMAGE_ASSETS, TestProject, TestProjectBuilder},
  },
  length::Length,
  project::{FontFace, FontType},
  publication::{GlyphRun, PaintOp},
  semantics::HeadingKey,
  typeset::{AnchorId, FootnoteId, HBoxContent, Line, LinkTarget, Page, PlacedBlock, PlacedTableRow, dump_pages},
};

/// `tests/text/` 直下で golden と比較しない fixture。`figure` / `svg_text` は画像の実体にレイアウトが依存し、
/// `index_baseline` / `keepwithnext` は直接アサートするテストの入力。
const NON_GOLDEN_FIXTURES: &[&str] = &["figure", "index_baseline", "keepwithnext", "svg_text"];

/// `compile()` を入口として fixture を組版し、`Publication` のダンプを返す。
fn dump_publication_of(name: &str) -> String {
  let compilation = TestProject::builder()
    .golden_fixture(name)
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("fixture {name} の compile は成功するはず: {:?}", failure.into_report()));
  return dump::dump_publication(&compilation.publication);
}

/// fixture を組版し、確定ページ列（`typeset::Page`）のダンプを返す。
fn dump_pages_of(name: &str) -> String {
  return dump_pages(&TestProject::builder().golden_fixture(name).build().laid_out().pages);
}

#[test]
fn layout_dumps_match_golden() {
  let _snapshots = test_support::lock_snapshots();
  glob!("../../../../tests/text", "*.sei", |path| {
    let name = path.file_stem().and_then(OsStr::to_str).expect("fixture 名は UTF-8 のはず");
    if NON_GOLDEN_FIXTURES.contains(&name) {
      return;
    }
    let dump = dump_publication_of(name);
    let mut settings = Settings::clone_current();
    settings.set_snapshot_path("../../tests/golden");
    settings.set_prepend_module_to_snapshot(false);
    settings.remove_snapshot_suffix();
    settings.bind(|| assert_snapshot!(name, dump));
  });
}

/// `dir` 直下で拡張子が `extension` のファイルの stem を集める。
fn file_stems(dir: &Path, extension: &str) -> BTreeSet<String> {
  return fs::read_dir(dir)
    .unwrap_or_else(|error| panic!("{} を読めるはず: {error}", dir.display()))
    .map(|entry| return entry.expect("ディレクトリの項目を読めるはず").path())
    .filter(|path| return path.extension().is_some_and(|found| return found == extension))
    .map(|path| return path.file_stem().and_then(OsStr::to_str).expect("ファイル名は UTF-8 のはず").to_owned())
    .collect();
}

#[test]
fn golden_snapshots_match_the_compared_fixtures() {
  // fixture を消す・改名すると glob の対象から黙って外れるので、承認済みのスナップショットと比較対象を突き合わせる
  let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
  let fixtures = file_stems(&manifest_dir.join("../../tests/text"), "sei");
  let excluded: BTreeSet<String> = NON_GOLDEN_FIXTURES.iter().map(|name| return (*name).to_owned()).collect();

  let snapshots = file_stems(&manifest_dir.join("tests/golden"), "snap");

  let stale: Vec<&String> = excluded.difference(&fixtures).collect();
  assert!(stale.is_empty(), "NON_GOLDEN_FIXTURES に tests/text に無い fixture がある: {stale:?}");
  let compared: BTreeSet<String> = fixtures.difference(&excluded).cloned().collect();
  let orphaned: Vec<&String> = snapshots.difference(&compared).collect();
  assert!(orphaned.is_empty(), "比較する fixture の無いスナップショットがある: {orphaned:?}");
  let unapproved: Vec<&String> = compared.difference(&snapshots).collect();
  assert!(unapproved.is_empty(), "承認済みのスナップショットが無い fixture がある: {unapproved:?}");
}

/// 組版中間表現を取り出すテストヘルパが `input::load` の横断検証を迂回していないことの検査。
///
/// 余白の合計が用紙幅を超える config × style は `typeset::PreparedGeometry::prepare`（config と style の
/// 両方を要求する横断検証）でしか検出できない。`TestProject::layout` が `input::load` を迂回すると、
/// この診断が出なくなって失敗する。
#[test]
fn layout_helper_reports_cross_input_layout_validation() {
  // 左右余白の合計（600mm）が fixture の用紙幅（595mm）を超える
  let project = TestProject::builder()
    .golden_fixture("text")
    .style_toml(|table| {
      test_support::set(table, "page", "margin_left", "300mm");
      test_support::set(table, "page", "margin_right", "300mm");
    })
    .build();

  let Err(failure) = project.layout() else {
    panic!("横断検証に失敗するはず");
  };

  // 段名 wrapper ではなく leaf の診断がそのまま出る
  let codes: Vec<String> = failure
    .diagnostics()
    .map(|diagnostic| return diagnostic.code().expect("leaf 診断は code を持つはず").to_string())
    .collect();
  assert_eq!(codes, vec!["typeset::geometry::horizontal_margins".to_string()]);
}

/// 索引マーカーを除けば本文レイアウトが変わらないことを確認する。
#[test]
fn index_marks_are_invisible_to_layout() {
  let with_index = dump_pages_of("index");
  let without_index = dump_pages_of("index_baseline");
  let body_page_count = without_index.lines().filter(|line| return line.starts_with("=== page ")).count();
  let mut page_index: isize = -1;
  let stripped_lines: Vec<&str> = with_index
    .lines()
    .filter(|line| {
      if line.starts_with("=== page ") {
        page_index += 1;
      }
      return usize::try_from(page_index).is_ok_and(|index| return index < body_page_count)
        && !line.starts_with("index ")
        && !line.starts_with("anchor id=\"index-page:");
    })
    .collect();
  let stripped = stripped_lines.iter().fold(String::new(), |mut acc, line| {
    acc.push_str(line);
    acc.push('\n');
    return acc;
  });

  assert_eq!(stripped, without_index, "\\index の有無で本文のレイアウトが変わってはならない");
}

/// ページ末尾のブロックが見出し行かを返す。
fn page_ends_with_heading(page: &Page) -> bool {
  let Some(PlacedBlock::Line { line, baseline_y }) = page.blocks.last() else {
    return false;
  };
  let top = *baseline_y - line.height;
  return page.anchors.iter().any(|anchor| {
    return matches!(anchor.id, AnchorId::Heading(_)) && (anchor.y - top).abs() < Length::pt(0.5);
  });
}

#[test]
fn keep_with_next_prevents_heading_orphan_end_to_end() {
  // 版面を小さくして見出しがページ境界に当たりやすくする（見出し + 本文数行は空ページに
  // 収まる大きさ）。keepwithnext.sei は見出し直前を filler で埋め、見出しがページ末尾に来る配置。
  let project = TestProject::builder()
    .sources(&["tests/text/keepwithnext.sei"])
    .config_toml(|table| test_support::set(table, "pdf", "height", "45mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_top", "10mm");
      test_support::set(table, "page", "margin_bottom", "10mm");
    })
    .build();

  let laid_out = project.laid_out();

  assert!(laid_out.pages.len() >= 2, "複数ページに分かれるはず: {} ページ", laid_out.pages.len());
  for (index, page) in laid_out.pages.iter().enumerate() {
    assert!(!page_ends_with_heading(page), "page {index} が見出しで終わっている（孤立）: {:#?}", page.blocks);
  }
}

/// 本文の段落を `count` 個並べた後に `tail` を置いたソース
fn paragraphs_then(count: usize, tail: &str) -> String {
  let mut source: String = (0..count).map(|i| return format!("段落{i}。\n\n")).collect();
  source.push_str(tail);
  return source;
}

/// 高さ 300mm の用紙に `testimage1.jpg` を登録して `source` を組む
fn short_pages(source: &str) -> Vec<Page> {
  return TestProject::builder()
    .source_text(source)
    .asset("./tests/image/testimage1.jpg")
    .config_toml(|table| test_support::set(table, "pdf", "height", "300mm"))
    .build()
    .laid_out()
    .pages;
}

/// 行の文字列が `needle` を含むページの index 列
fn pages_with_line_text(pages: &[Page], needle: &str) -> Vec<usize> {
  return pages_where(pages, |page| {
    return page.blocks.iter().any(|block| {
      let PlacedBlock::Line { line, .. } = block else {
        return false;
      };
      let mut text = String::new();
      for placed in &line.boxes {
        push_text(&placed.hbox.content, &mut text);
      }
      return text.contains(needle);
    });
  });
}

/// 文字列が `text` の表の行を持つページの index 列
fn pages_with_row(pages: &[Page], text: &str) -> Vec<usize> {
  return pages_where(pages, |page| return page_table_rows(page).any(|row| return table_row_text(row) == text));
}

/// 画像を持つページの index 列
fn image_pages(pages: &[Page]) -> Vec<usize> {
  return pages_where(pages, |page| {
    return page.blocks.iter().any(|block| return matches!(block, PlacedBlock::Image { .. }));
  });
}

/// 図の画像（40mm × 30mm）
const FIGURE_IMAGE: &str = "\\image[width=40mm, height=30mm]{./tests/image/testimage1.jpg}\n";

/// 図のキャプションは、上下どちらに置いても画像と同じページに置かれ、`label` の参照先も画像のページへ移る
#[test]
fn figure_caption_lands_on_the_page_of_its_image() {
  let caption = "\\caption{キャプション}\n";
  for (position, body) in [
    ("bottom", format!("{FIGURE_IMAGE}{caption}")),
    ("top", format!("{caption}{FIGURE_IMAGE}")),
  ] {
    for count in 0..=14 {
      let pages =
        short_pages(&paragraphs_then(count, &format!("\\begin{{figure}}[label=fig:x]\n{body}\\end{{figure}}\n")));

      let images = image_pages(&pages);
      assert_eq!(images.len(), 1, "count={count} position={position}: {images:?}");
      assert_eq!(pages_with_line_text(&pages, "キャプション"), images, "count={count} position={position}");
      let anchors = pages_where(&pages, |page| {
        return page.anchors.iter().any(|anchor| return matches!(anchor.id, AnchorId::Label(_)));
      });
      assert_eq!(anchors, images, "参照先は画像のページ: count={count} position={position}");
    }
  }
}

/// 見出し → 図 → 下キャプションの連鎖は、見出し・画像・キャプションが同じページに置かれる
#[test]
fn heading_figure_and_caption_share_a_page() {
  let tail =
    format!("\\section{{見出し}}\n\n\\begin{{figure}}\n{FIGURE_IMAGE}\\caption{{キャプション}}\n\\end{{figure}}\n");
  for count in 0..=14 {
    let pages = short_pages(&paragraphs_then(count, &tail));

    let images = image_pages(&pages);
    assert_eq!(pages_with_line_text(&pages, "見出し"), images, "count={count}");
    assert_eq!(pages_with_line_text(&pages, "キャプション"), images, "count={count}");
  }
}

/// 見出し → 本体行 1 行の表 → 下キャプションは、見出しを前ページに残さず 3 つが同じページに置かれる
#[test]
fn heading_single_row_table_and_caption_share_a_page() {
  let tail = "\\section{見出し}\n\n\\begin{table}\n\\row{Z0}\n\\caption{キャプション}\n\\end{table}\n";
  for count in 0..=24 {
    let pages = short_pages(&paragraphs_then(count, tail));

    let rows = pages_with_row(&pages, "Z0");
    assert_eq!(pages_with_line_text(&pages, "見出し"), rows, "count={count}");
    assert_eq!(pages_with_line_text(&pages, "キャプション"), rows, "count={count}");
  }
}

/// 分割しない表のキャプションは、上下どちらに置いても表の行と同じページに置かれる
#[test]
fn unbreakable_table_caption_lands_on_the_page_of_its_rows() {
  let rows = "\\row{U0}\n\\row{U1}\n\\row{U2}\n";
  let caption = "\\caption{キャプション}\n";
  for (position, body) in [
    ("bottom", format!("{rows}{caption}")),
    ("top", format!("{caption}{rows}")),
  ] {
    for count in 0..=14 {
      let pages =
        short_pages(&paragraphs_then(count, &format!("\\begin{{table}}[breakable=false]\n{body}\\end{{table}}\n")));

      let first = pages_with_row(&pages, "U0");
      assert_eq!(pages_with_row(&pages, "U2"), first, "count={count} position={position}");
      assert_eq!(pages_with_line_text(&pages, "キャプション"), first, "count={count} position={position}");
    }
  }
}

/// 分割できる表の下キャプションは最後の行と、上キャプションは最初の行と同じページに置かれる
#[test]
fn breakable_table_caption_stays_with_its_end_row() {
  let rows: String = (0..60).map(|i| return format!("\\row{{R{i}}}\n")).collect();
  let caption = "\\caption{キャプション}\n";
  for (position, body, end_row) in [
    ("bottom", format!("{rows}{caption}"), "R59"),
    ("top", format!("{caption}{rows}"), "R0"),
  ] {
    for count in 0..=14 {
      let pages = short_pages(&paragraphs_then(count, &format!("\\begin{{table}}\n{body}\\end{{table}}\n")));

      assert!(pages_with_row(&pages, "R0") != pages_with_row(&pages, "R59"), "表はページをまたぐ: count={count}");
      assert_eq!(
        pages_with_line_text(&pages, "キャプション"),
        pages_with_row(&pages, end_row),
        "count={count} position={position}"
      );
    }
  }
}

/// 副図の並びと図全体のキャプションは同じページに置かれる
#[test]
fn subfigure_row_and_figure_caption_share_a_page() {
  // 画像の高さ 25mm は、段落の数を変えると並びがページ下端にちょうど入り全体のキャプションだけが溢れる位置を通る
  let subfigure = |caption: &str| {
    return format!(
      "\\begin{{subfigure}}\n\\image[width=40mm, height=25mm]{{./tests/image/testimage1.jpg}}\n\\caption{{{caption}}}\n\
       \\end{{subfigure}}\n"
    );
  };
  let tail = format!(
    "\\begin{{figure}}\n{}{}\\caption{{キャプション}}\n\\end{{figure}}\n",
    subfigure("左"),
    subfigure("右")
  );
  for count in 0..=14 {
    let pages = short_pages(&paragraphs_then(count, &tail));

    let images = image_pages(&pages);
    assert_eq!(images.len(), 1, "副図の並びは 1 ページに置かれる: count={count} {images:?}");
    assert_eq!(pages_with_line_text(&pages, "キャプション"), images, "count={count}");
  }
}

/// 索引ページ（エントリのページ番号が内部リンクを張っているページ）かを返す。
///
/// 本文ページと区別するための判定。区分見出しの検査を索引ページに限ることで、たまたま同じ文字列の
/// 本文行を見出しと取り違えない。
fn is_index_page(page: &Page) -> bool {
  return page
    .links
    .iter()
    .any(|link| return matches!(link.target, LinkTarget::Internal(AnchorId::IndexPage(_))));
}

/// 行が索引の区分見出し（単独のラベル文字列だけの行）ならそのラベルを返す。
///
/// 区分ラベルの固定表は `typeset::pagination::index::grouping` が持つ。ここでは `index_groups.sei` が実際に
/// 生む見出しだけを見れば足りるので、判定は「1 グリフ列だけの行で、その文字列がラベルと一致する」形にする。
fn index_group_heading_label(block: &PlacedBlock) -> Option<String> {
  const LABELS: &[&str] = &[
    "A", "B", "C", "Z", "あ", "か", "さ", "た", "な", "は", "ま", "や", "ら", "わ", "Others",
  ];
  let PlacedBlock::Line { line, .. } = block else {
    return None;
  };
  let [single] = line.boxes.as_slice() else {
    return None;
  };
  let HBoxContent::Glyphs(run) = &single.hbox.content else {
    return None;
  };
  return LABELS.contains(&run.text.as_str()).then(|| return run.text.clone());
}

#[test]
fn index_group_heading_never_ends_a_column() {
  // 索引が複数の段・ページへ分かれる小さな版面にする（段組みは style.index.column_count = 2）。
  // 用紙高さだけを縮め、幅は既定のまま（幅を詰めると本文が 1 行 1 文字になり、見出しと同じ文字列の
  // 本文行が生まれてしまう）。
  let project = TestProject::builder()
    .sources(&["tests/text/index_groups.sei"])
    .config_toml(|table| test_support::set(table, "pdf", "height", "60mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_top", "10mm");
      test_support::set(table, "page", "margin_bottom", "10mm");
      test_support::set(table, "index", "group_headings", true);
    })
    .build();

  let laid_out = project.laid_out();

  // 見出し行の直後には必ず同じ段の中に次の行が来る（段が変わると baseline_y が上へ戻る）
  let mut heading_count = 0usize;
  for (page_index, page) in laid_out.pages.iter().enumerate().filter(|(_, page)| return is_index_page(page)) {
    for (block_index, block) in page.blocks.iter().enumerate() {
      let Some(label) = index_group_heading_label(block) else {
        continue;
      };
      let PlacedBlock::Line { baseline_y, .. } = block else {
        unreachable!("index_group_heading_label が Some を返すのは PlacedBlock::Line のときだけ");
      };
      heading_count += 1;
      let next = page.blocks.get(block_index + 1);
      let follows_in_same_column = matches!(
        next,
        Some(PlacedBlock::Line {
          baseline_y: next_baseline,
          ..
        }) if *next_baseline > *baseline_y
      );
      assert!(
        follows_in_same_column,
        "page {page_index} の区分見出し {label} が段末・ページ末に孤立している: {next:#?}"
      );
    }
  }
  assert!(heading_count >= 5, "区分見出しが十分に出ているはず: {heading_count} 個");
  assert!(laid_out.pages.len() >= 2, "索引が複数ページへ分かれるはず: {} ページ", laid_out.pages.len());
}

/// `figure.sei` の画像の確定描画寸法を文書順に集める。
fn figure_image_sizes() -> Vec<(Length, Length)> {
  let project = TestProject::builder().sources(&["tests/text/figure.sei"]).assets(FIGURE_IMAGE_ASSETS).build();
  let layout = project.layout().expect("figure.sei は組版できるはず");
  return layout
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Image { width, height, .. } => return Some((*width, *height)),
      _ => return None,
    })
    .collect();
}

#[test]
fn figure_images_resolve_to_expected_display_sizes() {
  // `figure.sei` は画像のサイズ指定 4 パターン（両指定 / width のみ / height のみ /
  // 両省略）と SVG・PDF（ページ選択・切り抜きと回転）を通す。`figure.sei` は画像実体への依存で golden の対象外なので、
  // 寸法の確定はこのテストが固定する（本文幅 = 段幅は 425mm）
  let expected = [
    (Length::mm(80.0), Length::mm(60.0)),     // testimage1 1252x830・両指定
    (Length::mm(80.0), Length::mm(120.0)),    // testimage2 1000x1500・width のみ → 高さは縦横比から
    (Length::mm(90.0), Length::mm(60.0)),     // testimage4 1200x800・height のみ → 幅は縦横比から
    (Length::mm(80.0), Length::mm(60.0)),     // testimage3 2348x3128・両指定
    (Length::mm(425.0), Length::mm(566.667)), // testimage5 756x1008・両省略 → 段幅いっぱい
    (Length::mm(80.0), Length::mm(48.0)),     // testimage6 SVG 200x120・width のみ
    (Length::mm(80.0), Length::mm(48.0)),     // vector1.pdf 200x120pt・page 省略（1 ページ）・width のみ
    (Length::mm(60.0), Length::mm(73.333)),   // vector2.pdf p2 共通部分 110x90 を回転 → 90x110・width のみ
    (Length::mm(60.0), Length::mm(30.0)),     // vector2.pdf p1 300x150・height のみ（同じ PDF の別ページ）
  ];

  let sizes = figure_image_sizes();

  assert_eq!(sizes.len(), expected.len(), "画像は 9 枚あるはず: {sizes:?}");
  for (index, ((width, height), (expected_width, expected_height))) in sizes.iter().zip(expected).enumerate() {
    assert!(
      (width.to_mm() - expected_width.to_mm()).abs() < 0.01,
      "画像 {index} の幅: actual={}mm expected={}mm",
      width.to_mm(),
      expected_width.to_mm()
    );
    assert!(
      (height.to_mm() - expected_height.to_mm()).abs() < 0.01,
      "画像 {index} の高さ: actual={}mm expected={}mm",
      height.to_mm(),
      expected_height.to_mm()
    );
  }
}

#[test]
fn figure_image_without_size_fits_two_column_width_not_text_width() {
  // 2 段組みでは本文の 1 段あたりの幅（本文区画の `PageGeometry::column_width`）が単段の `text_width`
  // （425mm）より狭い。サイズ両省略の画像（testimage5）は段幅いっぱいにフィットするので、
  // 本文パスの呼び出し元が誤って `text_width` を渡していれば幅は 425mm のままになり検出できる
  let project = TestProject::builder()
    .sources(&["tests/text/figure.sei"])
    .assets(FIGURE_IMAGE_ASSETS)
    .style_toml(|table| test_support::set(table, "columns", "count", 2))
    .build();
  let layout = project.layout().expect("figure.sei は 2 段組みでも組版できるはず");
  let sizes: Vec<(Length, Length)> = layout
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Image { width, height, .. } => return Some((*width, *height)),
      _ => return None,
    })
    .collect();

  // 9 枚中サイズ両省略は testimage5（5 番目、index 4）
  assert_eq!(sizes.len(), 9, "画像は 9 枚あるはず: {sizes:?}");
  let (width, height) = sizes[4];

  // 段間 18pt（既定）を引いた 2 段組みの段幅（実測して固定した値）
  let expected_width = Length::mm(209.325);
  let expected_height = Length::mm(279.1);
  assert!(
    (width.to_mm() - expected_width.to_mm()).abs() < 0.01,
    "2 段組みの段幅いっぱいにフィットするはず: actual={}mm expected={}mm",
    width.to_mm(),
    expected_width.to_mm()
  );
  assert!(
    (height.to_mm() - expected_height.to_mm()).abs() < 0.01,
    "縦横比から決まる高さ: actual={}mm expected={}mm",
    height.to_mm(),
    expected_height.to_mm()
  );
}

/// 2 段組みの `Ratio` 列は本文幅ではなく段幅を基準にする（表エンジンの列幅の基準と改ページの段幅が一致する）。
#[test]
fn ratio_column_resolves_against_the_column_width_in_two_columns() {
  let source = "\\begin{table}[columns=left, widths=0.5]\n\\row{A}\n\\end{table}\n";
  let rule_width = |columns: u32| {
    let laid_out = TestProject::builder()
      .source_text(source)
      .style_toml(move |table| test_support::set(table, "columns", "count", columns))
      .build()
      .laid_out();
    return laid_out
      .pages
      .iter()
      .flat_map(|page| return page.blocks.iter())
      .find_map(|block| match block {
        // 先頭の罫線は上端の枠罫で、幅は表の幅
        PlacedBlock::Table { rules, .. } => return rules.first().map(|rule| return rule.width),
        _ => return None,
      })
      .expect("上端の枠罫を持つ表があるはず");
  };

  let one = rule_width(1);
  let two = rule_width(2);

  // 1 段: 0.5 × 本文幅、2 段: 0.5 × (本文幅 − 段間 18pt（既定）) / 2
  let expected = (one * 2.0 - Length::pt(18.0)) / 4.0;
  assert!((two - expected).to_pt().abs() < 0.01, "1 段 {one:?} / 2 段 {two:?} / 期待 {expected:?}");
}

/// 確定ページ列の表の幅（上端の枠罫の幅）を文書順に集めるテストヘルパ
fn table_widths(pages: &[Page]) -> Vec<Length> {
  return pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Table { rules, .. } => return rules.first().map(|rule| return rule.width),
      _ => return None,
    })
    .collect();
}

/// 確定ページ列の画像の x と幅を文書順に集めるテストヘルパ
fn image_extents(pages: &[Page]) -> Vec<(Length, Length)> {
  return pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Image { x, width, .. } => return Some((*x, *width)),
      _ => return None,
    })
    .collect();
}

/// `actual` と `expected` が 0.01pt 以内で一致することを確かめる
fn assert_close(actual: Length, expected: Length, what: &str) {
  assert!((actual - expected).to_pt().abs() < 0.01, "{what}: actual={actual:?} expected={expected:?}");
}

/// 引用の中と、その中のリストの項目の中の `widths=*` の表と寸法を省略した画像は、字下げ後の幅いっぱいに広がる
#[test]
fn full_width_table_and_image_fill_the_indented_width() {
  let source = "\\begin{quote}\n引用の段落。\n\\begin{table}[widths=*]\n\\row{A}\n\\end{table}\n\\begin{figure}\n\
                \\image{./tests/image/testimage5.png}\n\\end{figure}\n\\begin{itemize}\n\\item{項目の段落。\n\
                \\begin{table}[widths=*]\n\\row{B}\n\\end{table}\n\\begin{figure}\n\\image{./tests/image/testimage5.png}\n\
                \\end{figure}\n}\n\\end{itemize}\n\\end{quote}\n";
  let laid_out = TestProject::builder()
    .source_text(source)
    .assets(&["./tests/image/testimage5.png"])
    .build()
    .laid_out();
  // 段幅 425mm、引用の字下げ 20pt（左右）、リストの字下げ 20pt（左）
  let in_quote = Length::mm(425.0) - Length::pt(40.0);
  let in_item = in_quote - Length::pt(20.0);

  let tables = table_widths(&laid_out.pages);
  let images = image_extents(&laid_out.pages);

  assert_eq!(tables.len(), 2, "{tables:?}");
  assert_close(tables[0], in_quote, "引用の中の表");
  assert_close(tables[1], in_item, "項目の中の表");
  assert_eq!(images.len(), 2, "{images:?}");
  assert_close(images[0].1, in_quote, "引用の中の画像の幅");
  assert_close(images[0].0, Length::pt(20.0), "引用の中の画像の x");
  assert_close(images[1].1, in_item, "項目の中の画像の幅");
  assert_close(images[1].0, Length::pt(40.0), "項目の中の画像の x");
}

/// 字下げが段の幅を使い切った引用の中の寸法を省略した画像は、利用幅（0）ではなく段幅を基準に広がる（0×0 にして消さない）
#[test]
fn image_without_size_in_exhausted_indents_takes_the_column_width() {
  let source =
    "\\begin{quote}\n引用。\n\\begin{figure}\n\\image{./tests/image/testimage5.png}\n\\end{figure}\n\\end{quote}\n";
  let laid_out = TestProject::builder()
    .source_text(source)
    .assets(&["./tests/image/testimage5.png"])
    .style_toml(|table| test_support::set(table, "quote", "indent", "300mm"))
    .build()
    .laid_out();

  let images = image_extents(&laid_out.pages);

  // 段幅 425mm に左右 300mm の字下げで利用幅は 0。画像は字下げの位置から段幅いっぱいの幅で置かれる
  assert_eq!(images.len(), 1, "{images:?}");
  assert_close(images[0].0, Length::mm(300.0), "画像の x");
  assert_close(images[0].1, Length::mm(425.0), "画像の幅");
}

/// リストの中の `Ratio` 列は字下げ後の幅に対する比で決まる
#[test]
fn ratio_column_in_a_list_resolves_against_the_indented_width() {
  let source = "\\begin{itemize}\n\\item{項目。\n\\begin{table}[columns=left, widths=0.5]\n\\row{A}\n\\end{table}\n}\n\
                \\end{itemize}\n";
  let laid_out = TestProject::builder().source_text(source).build().laid_out();

  let tables = table_widths(&laid_out.pages);

  assert_eq!(tables.len(), 1, "{tables:?}");
  assert_close(tables[0], (Length::mm(425.0) - Length::pt(20.0)) * 0.5, "比の列");
}

/// 2 段組みでは、引用の中の全幅の表は段幅（本文幅ではない）から字下げを引いた幅に収まる
#[test]
fn full_width_table_in_a_quote_fills_the_indented_column_in_two_columns() {
  let source = "\\begin{quote}\n引用。\n\\begin{table}[widths=*]\n\\row{A}\n\\end{table}\n\\end{quote}\n";
  let laid_out = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "columns", "count", 2))
    .build()
    .laid_out();

  let tables = table_widths(&laid_out.pages);

  // 段間 18pt（既定）
  assert_eq!(tables.len(), 1, "{tables:?}");
  assert_close(tables[0], (Length::mm(425.0) - Length::pt(18.0)) / 2.0 - Length::pt(40.0), "2 段組みの引用の中の表");
}

/// 用紙幅 150mm・左右余白 20mm（段幅 110mm）で本文 `source` を組み、`style` を style.toml に重ねた確定ページ列
fn narrow_pages(source: &str, style: impl Fn(&mut toml::value::Table) + 'static) -> Vec<Page> {
  return TestProject::builder()
    .source_text(source)
    .assets(&["./tests/image/testimage4.png"])
    .config_toml(|table| test_support::set(table, "pdf", "width", "150mm"))
    .style_toml(move |table| {
      test_support::set(table, "page", "margin_left", "20mm");
      test_support::set(table, "page", "margin_right", "20mm");
      style(table);
    })
    .build()
    .laid_out()
    .pages;
}

/// 文字列が `prefix` で始まる最初の本文の行の左端（行頭の箱の水平位置）と右端（行の実効幅）
fn line_edges_starting_with(pages: &[Page], prefix: &str) -> (Length, Length) {
  return pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::Line { line, .. } => {
        let mut text = String::new();
        for placed in &line.boxes {
          push_text(&placed.hbox.content, &mut text);
        }
        return text
          .starts_with(prefix)
          .then(|| return (line.boxes[0].dx, line.width().expect("テストが組む長さは値域内")));
      },
      _ => return None,
    })
    .unwrap_or_else(|| panic!("{prefix} で始まる行があるはず"));
}

/// 確定ページ列の表の左端と右端（上端の枠罫）を文書順に集めるテストヘルパ
fn table_edges(pages: &[Page]) -> Vec<(Length, Length)> {
  return pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Table { rules, .. } => return rules.first().map(|rule| return (rule.x, rule.x + rule.width)),
      _ => return None,
    })
    .collect();
}

/// リストの項目の中の表・画像は、同じ項目のマーカーの無い段落と同じ左端・右端・中央に置かれる（図表は中央寄せ固定なので、
/// 左端・右端は全幅の表で、中央は自然幅の表と画像で見る）
#[test]
fn blocks_in_a_list_line_up_with_the_paragraphs_of_the_item() {
  let source = "\\begin{itemize}\n\\item{マーカーの段落。\n\n\
                両端の段落は折り返すまで長くして、両端揃えの行の左端と右端が字下げ後の幅の端に揃うことを確かめる。\
                続けて同じ長さの文を足して、少なくとも二行に折り返すようにする。\n\
                \\begin{table}[widths=*]\n\\row{全幅の表}\n\\end{table}\n}\n\\end{itemize}\n\
                \\begin{center}\n\\begin{itemize}\n\\item{マーカーの段落。\n\n中央の段落。\n\
                \\begin{table}[widths=20mm]\n\\row{A}\n\\end{table}\n\\begin{figure}\n\
                \\image[width=20mm]{./tests/image/testimage4.png}\n\\end{figure}\n}\n\\end{itemize}\n\\end{center}\n";
  let pages = narrow_pages(source, |_| {});
  // 段幅 110mm、リストの字下げ 20pt（左）
  let left = Length::pt(20.0);
  let right = Length::mm(110.0);
  let center = (left + right) / 2.0;

  let (justified_left, justified_right) = line_edges_starting_with(&pages, "両端の段落");
  let (centered_left, centered_right) = line_edges_starting_with(&pages, "中央の段落");
  let tables = table_edges(&pages);
  let images = image_extents(&pages);

  assert_close(justified_left, left, "両端揃えの行の左端");
  assert_close(justified_right, right, "両端揃えの行の右端");
  assert_eq!(tables.len(), 2, "{tables:?}");
  assert_close(tables[0].0, left, "全幅の表の左端");
  assert_close(tables[0].1, right, "全幅の表の右端");
  assert_close((centered_left + centered_right) / 2.0, center, "中央寄せの行の中央");
  assert_close((tables[1].0 + tables[1].1) / 2.0, center, "自然幅の表の中央");
  assert_eq!(images.len(), 1, "{images:?}");
  assert_close(images[0].0 + images[0].1 / 2.0, center, "画像の中央");
}

/// リストの中のディスプレイ数式は、揃え（`[math.block].alignment`）と番号の位置を字下げ後の幅の中で決める
#[test]
fn display_math_in_a_list_aligns_and_numbers_within_the_indented_width() {
  let source = "\\begin{itemize}\n\\item{項目。\n\\begin{equation}\na = b\n\\end{equation}\n}\n\\end{itemize}\n";
  // 段幅 110mm、リストの字下げ 20pt（左）
  let left = Length::pt(20.0);
  let right = Length::mm(110.0);
  for (alignment, number_side) in [("left", "right"), ("center", "right"), ("right", "left")] {
    let pages = narrow_pages(source, move |table| {
      test_support::set_math_block(table, "alignment", alignment);
      test_support::set_math_block(table, "number_side", number_side);
    });

    let (x, width, number_x, number_width) = pages
      .iter()
      .flat_map(|page| return page.blocks.iter())
      .find_map(|block| match block {
        PlacedBlock::MathBlock {
          body, x, numbers, ..
        } => {
          return Some((*x, body.width, numbers[0].x, numbers[0].content.width));
        },
        _ => return None,
      })
      .expect("番号付きのディスプレイ数式があるはず");

    let (body_edge, expected) = match alignment {
      "left" => (x, left),
      "center" => (x + width / 2.0, (left + right) / 2.0),
      _ => (x + width, right),
    };
    assert_close(body_edge, expected, &format!("{alignment} の本体"));
    if number_side == "right" {
      assert_close(number_x + number_width, right, &format!("{alignment} の右の番号"));
    } else {
      assert_close(number_x, left, &format!("{alignment} の左の番号"));
    }
  }
}

/// 表のセルの箱（分数・根号の部品と、折り返した続き行まで）が自分の行帯に収まり、同じページの行どうしが
/// 重ならないことを確認する。
#[test]
fn table_cell_boxes_stay_inside_their_row() {
  // fixture 名と、その fixture の表の行の最小数（空振り検知）
  for (fixture, min_rows) in [
    ("table_math", 7),
    ("table_rowspan", 11),
    ("table_wrap", 20),
    ("table_wrap_hyphenation", 2),
  ] {
    let laid_out = TestProject::builder().golden_fixture(fixture).build().laid_out();

    let mut row_count = 0;
    for (page_index, page) in laid_out.pages.iter().enumerate() {
      let mut previous_bottom: Option<Length> = None;
      for row in page_table_rows(page) {
        row_count += 1;
        let bottom = row.top_y + row.height;
        if let Some(previous_bottom) = previous_bottom {
          assert!(
            row.top_y >= previous_bottom,
            "{fixture} page {page_index}: 行の上端 {} が前の行の下端 {previous_bottom} より上にある",
            row.top_y
          );
        }
        previous_bottom = Some(bottom);
        for placed in &row.boxes {
          assert_inside_band(
            placed.hbox.height,
            placed.hbox.depth,
            &placed.hbox.content,
            row.baseline_y - placed.dy,
            row.top_y,
            bottom,
          );
        }
      }
    }

    assert!(row_count >= min_rows, "{fixture}.sei の表は {min_rows} 行以上あるはず: {row_count} 行");
  }
}

/// ページ `page` に置かれた表の行を上から順に返すテストヘルパ
fn page_table_rows(page: &Page) -> impl Iterator<Item = &PlacedTableRow> {
  return page
    .blocks
    .iter()
    .filter_map(|block| match block {
      PlacedBlock::Table { rows, .. } => return Some(rows),
      _ => return None,
    })
    .flatten();
}

/// 箱の内容のグリフ列の文字列を `text` へ足すテストヘルパ（Atom は子を前から辿る）
fn push_text(content: &HBoxContent, text: &mut String) {
  match content {
    HBoxContent::Glyphs(run) => text.push_str(&run.text),
    HBoxContent::Atom(children) => {
      for child in children {
        push_text(&child.hbox.content, text);
      }
    },
    HBoxContent::Rule { .. } => {},
  }
}

/// 表の行 `row` に描くグリフ列の文字列を、箱の順（左のセルから、セル内は前から）につないで返すテストヘルパ
fn table_row_text(row: &PlacedTableRow) -> String {
  let mut text = String::new();
  for placed in &row.boxes {
    push_text(&placed.hbox.content, &mut text);
  }
  return text;
}

/// Flex 列（`widths=auto *`）を持つ表が、`widths=*` だけの表と同じ幅（段幅ちょうど）に収まる
#[test]
fn flex_table_fills_the_column_width() {
  let laid_out = TestProject::builder()
    .golden_fixture("table_wrap")
    .config_toml(|table| test_support::set(table, "pdf", "width", "150mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_left", "20mm");
      test_support::set(table, "page", "margin_right", "20mm");
    })
    .build()
    .laid_out();
  // 1 段組み（既定）の段幅は用紙幅 − 左右余白
  let column_width = Length::mm(150.0) - (Length::mm(20.0) + Length::mm(20.0));

  // 比べる 2 表は先頭行の文字列（語間は glue なので文字列に入らない）で探し、幅は上端の枠罫（表の幅）から取る
  let rule_widths: Vec<Length> = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .filter_map(|block| match block {
      PlacedBlock::Table { rows, rules } => {
        let text = table_row_text(rows.first()?);
        let compared = text.starts_with("説明") || text == "Flex列だけの表";
        return compared.then(|| return rules.first().map(|rule| return rule.width)).flatten();
      },
      _ => return None,
    })
    .collect();

  assert_eq!(rule_widths.len(), 2, "比べる 2 表の上端の枠罫の 2 本のはず: {rule_widths:?}");
  assert_eq!(rule_widths, vec![column_width; 2], "auto + Flex の表と Flex だけの表はどちらも段幅ちょうどのはず");
}

/// 折り返した行は分割されずに 1 単位で次のページへ送られ、改ページ後のヘッダは初出と同じ折り返しで再掲される
#[test]
fn wrapped_table_rows_move_whole_with_the_wrapped_head() {
  let laid_out = TestProject::builder()
    .golden_fixture("table_wrap")
    .config_toml(|table| test_support::set(table, "pdf", "height", "60mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_top", "10mm");
      test_support::set(table, "page", "margin_bottom", "10mm");
    })
    .build()
    .laid_out();
  let page_limit = Length::mm(60.0) - Length::mm(10.0);

  // 見出し「見出し」を含む \head を持つ表は (g) だけで、その表の断片は先頭行がヘッダ（初出か再掲）
  let fragments: Vec<(usize, &Vec<PlacedTableRow>)> = laid_out
    .pages
    .iter()
    .enumerate()
    .flat_map(|(page_index, page)| {
      return page.blocks.iter().filter_map(move |block| match block {
        PlacedBlock::Table { rows, .. } => return Some((page_index, rows)),
        _ => return None,
      });
    })
    .filter(|(_, rows)| return rows.first().is_some_and(|row| return table_row_text(row).contains("見出し")))
    .collect();
  let head_layout = |row: &PlacedTableRow| -> Vec<(Length, Length)> {
    return row.boxes.iter().map(|placed| return (placed.dx, placed.dy)).collect();
  };

  assert!(fragments.len() >= 2, "(g) の表は 2 ページ以上に分かれるはず: {} 断片", fragments.len());
  let first_head = head_layout(&fragments[0].1[0]);
  assert!(first_head.iter().any(|(_, dy)| return *dy < Length::ZERO), "初出ヘッダは折り返して続き行を持つはず");
  for (page_index, rows) in &fragments[1..] {
    assert_eq!(head_layout(&rows[0]), first_head, "page {page_index}: 再掲ヘッダは初出と同じ箱の並びのはず");
  }
  let body_texts: Vec<String> =
    fragments.iter().flat_map(|(_, rows)| return rows[1..].iter().map(table_row_text)).collect();
  assert_eq!(body_texts.len(), 12, "(g) の本文行は 12 行がそれぞれ 1 回だけ置かれるはず: {body_texts:?}");
  for number in 1..=12 {
    let marker = format!("行{number:02}");
    let count = body_texts.iter().filter(|text| return text.contains(&marker)).count();
    assert_eq!(count, 1, "{marker} の行は分割されず 1 回だけ現れるはず: {body_texts:?}");
  }
  for (page_index, rows) in &fragments {
    for row in *rows {
      assert!(row.top_y + row.height <= page_limit, "page {page_index}: 行の下端が本文の下限を超えている");
    }
  }
}

/// 行結合でつながる行は 1 単位で改ページされ、2 行の結合でできたヘッダは改ページ後も 1 つの集まりで再掲される
#[test]
fn row_span_groups_move_whole_and_repeat_in_the_head() {
  let groups: String = (1..=12)
    .map(|number| return format!("\\row{{\\cell[rowspan=2]{{群{number:02}}} & 上}}\n\\row{{ & 下}}\n"))
    .collect();
  let source = format!(
    "\\begin{{table}}[columns=left left]\n\\head{{\\row{{\\cell[rowspan=2]{{見出し}} & 年}}\\row{{ & 期}}}}\n{groups}\\end{{table}}\n"
  );
  let laid_out = TestProject::builder()
    .source_text(&source)
    .config_toml(|table| test_support::set(table, "pdf", "height", "60mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_top", "10mm");
      test_support::set(table, "page", "margin_bottom", "10mm");
    })
    .build()
    .laid_out();
  let page_limit = Length::mm(60.0) - Length::mm(10.0);

  // 文書の表は 1 つだけなので、どの表の断片もこの表のもの
  let fragments: Vec<(usize, &Vec<PlacedTableRow>)> = laid_out
    .pages
    .iter()
    .enumerate()
    .flat_map(|(page_index, page)| {
      return page.blocks.iter().filter_map(move |block| match block {
        PlacedBlock::Table { rows, .. } => return Some((page_index, rows)),
        _ => return None,
      });
    })
    .collect();

  assert!(fragments.len() >= 2, "表は 2 ページ以上に分かれるはず: {} 断片", fragments.len());
  let first_head = table_row_text(&fragments[0].1[0]);
  assert!(first_head.contains("見出し年期"), "初出ヘッダは 2 行の結合が 1 つの行に畳まれるはず: {first_head}");
  for (page_index, rows) in &fragments[1..] {
    assert_eq!(table_row_text(&rows[0]), first_head, "page {page_index}: 再掲ヘッダは初出と同じ 1 つの集まりのはず");
  }
  let body_texts: Vec<String> =
    fragments.iter().flat_map(|(_, rows)| return rows[1..].iter().map(table_row_text)).collect();
  for number in 1..=12 {
    let marker = format!("群{number:02}");
    let rows: Vec<&String> = body_texts.iter().filter(|text| return text.contains(&marker)).collect();
    assert_eq!(rows.len(), 1, "{marker} の集まりは分割されず 1 回だけ現れるはず: {body_texts:?}");
    assert!(
      rows[0].contains('上') && rows[0].contains('下'),
      "{marker} の集まりは結合した 2 行を持つはず: {}",
      rows[0]
    );
  }
  for (page_index, rows) in &fragments {
    for row in *rows {
      assert!(row.top_y + row.height <= page_limit, "page {page_index}: 行の下端が本文の下限を超えている");
    }
  }
}

/// ベースライン `baseline_y`（ページ上端から下向き）に置いた高さ `height`・深さ `depth` の箱と、その Atom の子孫が
/// 行帯 `[top, bottom]` に収まることを確認する。
fn assert_inside_band(
  height: Length,
  depth: Length,
  content: &HBoxContent,
  baseline_y: Length,
  top: Length,
  bottom: Length,
) {
  let box_top = baseline_y - height;
  let box_bottom = baseline_y + depth;
  assert!(
    top <= box_top && box_bottom <= bottom,
    "箱 [{box_top}, {box_bottom}] が行帯 [{top}, {bottom}] からはみ出している"
  );
  if let HBoxContent::Atom(children) = content {
    for child in children {
      assert_inside_band(child.hbox.height, child.hbox.depth, &child.hbox.content, baseline_y - child.dy, top, bottom);
    }
  }
}

/// 脚注本体の先頭行の先頭ボックス（脚注エリア側の上付きマーカー）に描かれた番号を読む。
///
/// マーカーは `InlineNode::Raise` なので `HBoxContent::Atom` の子にグリフ列を持つ。既定の
/// `marker_format`（`{number}`）では番号の数字だけが並ぶ。
fn footnote_marker_number(blocks: &[PlacedBlock]) -> u32 {
  let marker = blocks
    .iter()
    .find_map(|block| match block {
      PlacedBlock::Line { line, .. } => return line.boxes.first(),
      _ => return None,
    })
    .expect("脚注本体は先頭行にマーカーを持つはず");
  let HBoxContent::Atom(children) = &marker.hbox.content else {
    panic!("脚注マーカーは上付きの閉じた箱のはず: {marker:?}");
  };
  let text: String = children
    .iter()
    .filter_map(|child| match &child.hbox.content {
      HBoxContent::Glyphs(run) => return Some(run.text.as_str()),
      HBoxContent::Atom(_) | HBoxContent::Rule { .. } => return None,
    })
    .collect();
  return text.parse().unwrap_or_else(|_| panic!("マーカーは番号の数字だけのはず: {text:?}"));
}

/// fixture `fixture` を指定の採番方式（style.toml の `[footnote].numbering` の値）で組版し、
/// ページごとに、そのページで始まる脚注のマーカー番号列を返すテストヘルパ
fn footnote_numbers_per_page(fixture: &str, numbering: &'static str) -> Vec<Vec<u32>> {
  // 採番方式は fixture 差分の既定値を上書きする（`golden_fixture` の後に適用される）
  let laid_out = TestProject::builder()
    .golden_fixture(fixture)
    .style_toml(move |table| test_support::set(table, "footnote", "numbering", numbering))
    .build()
    .laid_out();
  return laid_out
    .pages
    .iter()
    .map(|page| {
      return page
        .footnotes
        .iter()
        .filter(|footnote| return !footnote.continued)
        .map(|footnote| return footnote_marker_number(&footnote.blocks))
        .collect();
    })
    .collect();
}

#[test]
fn per_page_footnote_numbering_restarts_on_each_page() {
  let per_page = footnote_numbers_per_page("footnote_per_page", "per_page");

  // 脚注を持つページが 2 つ以上あり（空振りでないこと）、どのページも 1 から始まる連番。
  // 入力は 1 ページ目に 10 個置くので、2 ページ目は通し番号なら 11 以降＝マーカーが 2 桁になる。
  // ページ単位採番では 1 桁に縮み、その幅の変化が行分割へ跳ね返る循環を踏んだうえで収束している。
  let pages_with_footnotes: Vec<&Vec<u32>> = per_page.iter().filter(|numbers| return !numbers.is_empty()).collect();
  assert!(pages_with_footnotes.len() >= 2, "脚注が 2 ページ以上に分かれるはず: {per_page:?}");
  for numbers in pages_with_footnotes {
    let expected: Vec<u32> = (1..=u32::try_from(numbers.len()).expect("脚注数は u32 に収まる")).collect();
    assert_eq!(*numbers, expected, "各ページの脚注番号は 1 からの連番のはず: {per_page:?}");
  }
}

#[test]
fn per_page_numbering_counts_table_cell_footnotes() {
  let per_page = footnote_numbers_per_page("table_footnote", "per_page");

  // 本文の脚注と表セルの脚注を通して、各ページ 1 からの連番（再掲ヘッダは本体を持たないので数えない）
  let pages_with_footnotes: Vec<&Vec<u32>> = per_page.iter().filter(|numbers| return !numbers.is_empty()).collect();
  assert!(pages_with_footnotes.len() >= 2, "脚注が 2 ページ以上に分かれるはず: {per_page:?}");
  for numbers in pages_with_footnotes {
    let expected: Vec<u32> = (1..=u32::try_from(numbers.len()).expect("脚注数は u32 に収まる")).collect();
    assert_eq!(*numbers, expected, "各ページの脚注番号は 1 からの連番のはず: {per_page:?}");
  }
}

/// `project` を組版し、最初の脚注本体の先頭行のグリフ列を出現順に返す
fn footnote_first_line_runs(project: &TestProject) -> Vec<LineRun> {
  let laid_out = project.laid_out();
  let line = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.footnotes.iter())
    .flat_map(|footnote| return footnote.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::Line { line, .. } => return Some(line),
      _ => return None,
    })
    .expect("脚注本体の行が 1 つはあるはず");
  return line_runs(line);
}

#[test]
fn footnote_markers_use_serif_by_default() {
  let project = TestProject::builder().source_text("\\sans{a\\footnote{note}}\n").build();

  let body_runs = first_line_parts_of(&project).0;
  let footnote_runs = footnote_first_line_runs(&project);

  let serif = FontFace::primary(FontType::Serif);
  assert_eq!(run_with_text(&body_runs, "1").run.face, serif, "本文中のマークは外側の \\sans を継がない");
  assert_eq!(run_with_text(&footnote_runs, "1").run.face, serif, "脚注本体先頭のマーク");
}

#[test]
fn footnote_markers_follow_marker_typeface() {
  let project = TestProject::builder()
    .source_text("a\\footnote{note}\n")
    .style_toml(|table| {
      test_support::set(table, "footnote", "marker_typeface", "sans_serif");
      test_support::set(table, "footnote", "marker_format", "注{number}");
    })
    .build();

  let body_runs = first_line_parts_of(&project).0;
  let footnote_runs = footnote_first_line_runs(&project);

  for runs in [&body_runs, &footnote_runs] {
    assert_eq!(run_with_text(runs, "1").run.face, FontFace::primary(FontType::SansSerif), "マークの数字");
    assert_eq!(run_with_text(runs, "注").run.face, FontFace::primary(FontType::JapaneseSansSerif), "マークの和文字");
  }
  assert_eq!(
    run_with_text(&footnote_runs, "note").run.face,
    FontFace::primary(FontType::Serif),
    "脚注本文へは漏れない"
  );
}

/// `predicate` を満たすページの index 列を返すテストヘルパ
fn pages_where(pages: &[Page], predicate: impl Fn(&Page) -> bool) -> Vec<usize> {
  return pages
    .iter()
    .enumerate()
    .filter(|(_, page)| return predicate(page))
    .map(|(index, _)| return index)
    .collect();
}

/// 表セルの脚注は出現順に一度ずつ本体が出て、マーカーと本体の番号が一致する
#[test]
fn table_cell_footnotes_land_once_in_source_order() {
  let laid_out = TestProject::builder().golden_fixture("table_footnote").build().laid_out();

  let starts: Vec<(u32, u32)> = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.footnotes.iter().filter(|footnote| return !footnote.continued))
    .map(|footnote| return (footnote.index, footnote_marker_number(&footnote.blocks)))
    .collect();

  // 本文 1・ヘッダ 1・本文セル 6・キャプション 1
  let expected: Vec<(u32, u32)> = (0..9).map(|index| return (index, index + 1)).collect();
  assert_eq!(starts, expected, "出現順（本文 → ヘッダ → 本文セル → キャプション）に一度ずつ・番号は index + 1");
  // 長い脚注本体が次ページへ繰り越され、本文（表の行）と脚注が重ならない
  assert!(
    laid_out
      .pages
      .iter()
      .any(|page| return page.footnotes.iter().any(|footnote| return footnote.continued)),
    "長い脚注本体が繰り越されるはず（空振り検知）"
  );
  for (index, page) in laid_out.pages.iter().enumerate() {
    let Some(body_bottom) = page.blocks.iter().filter_map(block_bottom).reduce(Length::max) else {
      continue;
    };
    let Some(footnote_top) = page
      .footnotes
      .iter()
      .flat_map(|footnote| return &footnote.blocks)
      .filter_map(block_top)
      .reduce(Length::min)
    else {
      continue;
    };
    assert!(footnote_top >= body_bottom, "page {index}: 本文の下端と脚注の上端が重なっている");
  }
}

/// 再掲ヘッダのマーカーのリンクは、初出ヘッダのページにある脚注本体（index 1）を指す
#[test]
fn repeated_head_marker_links_to_the_first_head_footnote_body() {
  let laid_out = TestProject::builder().golden_fixture("table_footnote").build().laid_out();
  let head = AnchorId::Footnote(FootnoteId::new(1));

  let linking = pages_where(&laid_out.pages, |page| {
    return page.links.iter().any(|link| return link.target == LinkTarget::Internal(head.clone()));
  });
  let anchored = pages_where(&laid_out.pages, |page| return page.anchors.iter().any(|anchor| return anchor.id == head));
  let bodies =
    pages_where(&laid_out.pages, |page| return page.footnotes.iter().any(|footnote| return footnote.index == 1));

  assert!(linking.len() >= 2, "ヘッダが再掲されているはず（空振り検知）: {linking:?}");
  assert_eq!(bodies, vec![linking[0]], "本体は初出ヘッダのページに一度だけ");
  assert_eq!(anchored, bodies, "リンクの到達先は初出の本体だけ");
}

/// 表セルの脚注本体の `\index` は脚注本体が置かれたページに載る（以前は脚注ごと落ちていた）
#[test]
fn index_in_table_footnote_body_lands_on_the_footnote_page() {
  let laid_out = TestProject::builder().golden_fixture("table_footnote").build().laid_out();

  let pages = pages_where(&laid_out.pages, |page| {
    return page.index_entries.iter().any(|entry| return entry.word == "表脚注語");
  });

  assert_eq!(pages.len(), 1, "索引語が落ちずに 1 ページに載るはず: {pages:?}");
  // 本文 1・ヘッダ 1・左右 2・1 セル 2 の次（index 6）が索引語を持つ脚注
  let footnote_page = pages_where(&laid_out.pages, |page| {
    return page.footnotes.iter().any(|footnote| return footnote.index == 6 && !footnote.continued);
  });
  assert_eq!(pages, footnote_page, "索引語は脚注本体のページに帰属する");
}

/// `\index` の出現ページが「マーカーを含む内容が実際に置かれたページ」になることを、
/// 脚注のページ繰越と表のページ跨ぎの両方で end-to-end に確かめる。
///
/// 帰属を決める `crate::typeset::breaking` 側の単体テストと違い、こちらはソース（`.sei`）から
/// 確定ページまでを通すので、frontend の許可・lowering・collector の配線が繋がっていないと落ちる。
#[test]
fn index_entries_follow_the_page_the_content_lands_on() {
  let laid_out = TestProject::builder().golden_fixture("index_split").build().laid_out();

  // 索引語ごとに、載っているページ index の集合を作る
  let pages_of = |word: &str| -> Vec<usize> {
    return laid_out
      .pages
      .iter()
      .enumerate()
      .filter(|(_, page)| return page.index_entries.iter().any(|entry| return entry.word == word))
      .map(|(index, _)| return index)
      .collect();
  };
  // 脚注が繰越されている（空振り検知）
  let carried = laid_out
    .pages
    .iter()
    .position(|page| return page.footnotes.iter().any(|f| return f.continued))
    .unwrap_or_else(|| panic!("脚注が分割されて繰越が生じるはず: {:?}", laid_out.pages.len()));
  assert!(carried > 0, "繰越は 2 ページ目以降に現れるはず");
  assert_eq!(pages_of("脚注冒頭"), vec![carried - 1], "脚注本体の先頭行はマーカーのあるページに残る");
  assert_eq!(pages_of("脚注繰越"), vec![carried], "繰越された行の索引語は繰越先ページへ帰属する");

  // 表は 2 ページ以上に跨り、各行の索引語は自分の行が落ちたページにだけ現れる
  let row_pages: Vec<Vec<usize>> = (1..=16).map(|i| return pages_of(&format!("表{i}"))).collect();
  for (i, pages) in row_pages.iter().enumerate() {
    assert_eq!(pages.len(), 1, "表 {} 行目の索引語はちょうど 1 ページに載るはず: {row_pages:?}", i + 1);
  }
  let first = row_pages[0][0];
  let last = row_pages[15][0];
  assert!(last > first, "表がページを跨いでいるはず（空振り検知）: {row_pages:?}");
  assert!(row_pages.windows(2).all(|w| return w[0][0] <= w[1][0]), "行の順序どおりに並ぶはず: {row_pages:?}");
}

/// 脚注本体のリンクが、その行が落ちたページのクリック矩形になることを end-to-end で確かめる
///
/// `footnote_split.sei` の長い脚注は前半に `\href`、繰越される後半に `\ref` を持つ。帰属を決める
/// `crate::typeset::breaking` 側の単体テストと違い、こちらはソース（`.sei`）から確定ページまでを
/// 通すので、frontend・lowering・collector の配線が繋がっていないと落ちる。ページ index は
/// 版面の都合で動きうるので、繰越が起きたページを基準に相対で見る。
#[test]
fn footnote_links_follow_the_page_the_line_lands_on() {
  let laid_out = TestProject::builder().golden_fixture("footnote_split").build().laid_out();

  // 脚注が繰越されている（空振り検知）
  let carried = laid_out
    .pages
    .iter()
    .position(|page| return page.footnotes.iter().any(|f| return f.continued))
    .unwrap_or_else(|| panic!("脚注が分割されて繰越が生じるはず: {} ページ", laid_out.pages.len()));
  assert!(carried > 0, "繰越は 2 ページ目以降に現れるはず");

  // 折り返しで矩形が 2 つに割れることがあるので、個数ではなく「あるか」で見る。
  // 本文中の脚注マーカーも内部リンクを作るので、`\ref` の到達先 namespace（`Label`）で絞る。
  let pages_with = |predicate: &dyn Fn(&LinkTarget) -> bool| -> Vec<usize> {
    return laid_out
      .pages
      .iter()
      .enumerate()
      .filter(|(_, page)| return page.links.iter().any(|link| return predicate(&link.target)))
      .map(|(index, _)| return index)
      .collect();
  };
  let external =
    pages_with(&|target| return matches!(target, LinkTarget::External(uri) if uri == "https://example.com"));
  let reference = pages_with(&|target| return matches!(target, LinkTarget::Internal(AnchorId::Label(_))));
  assert_eq!(external, vec![carried - 1], "脚注本体の前半のリンクはマーカーのあるページに残る");
  assert_eq!(reference, vec![carried], "繰越された行のリンクは繰越先ページのクリック矩形になる");
}

#[test]
fn long_footnote_splits_across_pages_without_overlapping_body() {
  let laid_out = TestProject::builder().golden_fixture("footnote_split").build().laid_out();

  // 最初の脚注（index 0）の続きが次ページへ繰り越される
  let fragments: Vec<Vec<(u32, bool)>> = laid_out
    .pages
    .iter()
    .map(|page| return page.footnotes.iter().map(|f| return (f.index, f.continued)).collect())
    .collect();
  let carried = fragments
    .iter()
    .position(|page| return page.iter().any(|(_, continued)| return *continued))
    .unwrap_or_else(|| panic!("脚注が分割されて繰越が生じるはず（空振り検知）: {fragments:?}"));
  assert!(carried > 0, "繰越は 2 ページ目以降に現れるはず: {fragments:?}");
  // 繰越はそのページの脚注領域の先頭（自前の脚注より前）に置かれる
  assert_eq!(fragments[carried].first(), Some(&(0, true)), "繰越が脚注領域の先頭のはず: {fragments:?}");
  assert!(
    fragments[carried].iter().any(|(index, continued)| return *index == 1 && !continued),
    "繰越先ページの自前の脚注が繰越の後ろに積まれるはず: {fragments:?}"
  );
  // 本文と脚注が重ならない（繰越ページも含めて）
  for (index, page) in laid_out.pages.iter().enumerate() {
    let Some(body_bottom) = page.blocks.iter().filter_map(block_bottom).reduce(Length::max) else {
      continue;
    };
    let Some(footnote_top) =
      page.footnotes.iter().flat_map(|f| return &f.blocks).filter_map(block_top).reduce(Length::min)
    else {
      continue;
    };
    assert!(
      footnote_top >= body_bottom,
      "page {index}: 本文の下端 {} と脚注の上端 {} が重なっている",
      body_bottom.to_pt(),
      footnote_top.to_pt()
    );
  }
}

/// 配置済みブロックの上端（脚注領域の重なり判定に使う。行・罫線のみを見る）
fn block_top(block: &PlacedBlock) -> Option<Length> {
  return match block {
    PlacedBlock::Line { line, baseline_y } => Some(*baseline_y - line.height),
    PlacedBlock::Rule { y, .. } => Some(*y),
    _ => None,
  };
}

/// 配置済みブロックの下端（本文の重なり判定に使う。行と、表の行・罫線を見る）
fn block_bottom(block: &PlacedBlock) -> Option<Length> {
  return match block {
    PlacedBlock::Line { line, baseline_y } => Some(*baseline_y + line.depth),
    PlacedBlock::Table { rows, rules } => rows
      .iter()
      .map(|row| return row.top_y + row.height)
      .chain(rules.iter().map(|rule| return rule.y + rule.height))
      .max(),
    _ => None,
  };
}

#[test]
fn continuous_footnote_numbering_runs_through_pages() {
  let continuous = footnote_numbers_per_page("footnote_per_page", "continuous");

  let flattened: Vec<u32> = continuous.iter().flatten().copied().collect();
  let expected: Vec<u32> = (1..=u32::try_from(flattened.len()).expect("脚注数は u32 に収まる")).collect();
  assert_eq!(flattened, expected, "通し採番はページをまたいで連番のはず: {continuous:?}");
}

#[test]
fn layout_dump_changes_with_line_height() {
  // 行送り（line_height_factor）だけを変えた 2 スタイル。行送りは 2 行目以降の
  // ベースライン送りに効くため、複数行が縦に並ぶ入力（itemize）を対象にする。
  let taller = TestProject::builder()
    .golden_fixture("itemize")
    .style_toml(|table| {
      let base = table["text"]["line_height_factor"]
        .as_float()
        .expect("fixture style.toml は [text].line_height_factor を持つはず");
      test_support::set(table, "text", "line_height_factor", base + 0.5);
    })
    .build();

  let base_dump = dump_pages_of("itemize");
  let taller_dump = dump_pages(&taller.laid_out().pages);

  assert_ne!(base_dump, taller_dump);
}

#[test]
fn layout_dump_changes_with_punctuation_spacing() {
  // 和文約物アキ調整（JIS X 4051）の on/off だけを変えた 2 スタイル。
  // 約物が密な入力（yakumono）で連続約物の詰め・約物の収縮点化が座標差として現れる。
  let disabled = TestProject::builder()
    .golden_fixture("yakumono")
    .style_toml(|table| test_support::set(table, "text", "punctuation_spacing", false))
    .build();

  let enabled_dump = dump_pages_of("yakumono");
  let disabled_dump = dump_pages(&disabled.laid_out().pages);

  assert_ne!(enabled_dump, disabled_dump);
}

/// fixture を組版した確定ページ列を返す。`alignment` が `Some` なら `[text].alignment` をその値にする。
fn pages_with_text_alignment(name: &str, alignment: Option<&'static str>) -> Vec<Page> {
  let mut builder = TestProject::builder().golden_fixture(name);
  if let Some(alignment) = alignment {
    builder = builder.style_toml(move |table| test_support::set(table, "text", "alignment", alignment));
  }
  return builder.build().laid_out().pages;
}

#[test]
fn text_alignment_leaves_kind_specific_alignment_untouched() {
  // 本文の行数が揃えで変わり縦位置はずれうるので、水平位置だけを比べる
  let footnote_dx = |pages: &[Page]| {
    return pages
      .iter()
      .flat_map(|page| return page.footnotes.iter())
      .flat_map(|footnote| return footnote.blocks.iter())
      .flat_map(|block| match block {
        PlacedBlock::Line { line, .. } => return line.boxes.iter().map(|placed| return placed.dx).collect::<Vec<_>>(),
        _ => return Vec::new(),
      })
      .collect::<Vec<Length>>();
  };
  let math_x = |pages: &[Page]| {
    return pages
      .iter()
      .flat_map(|page| return page.blocks.iter())
      .filter_map(|block| match block {
        PlacedBlock::MathBlock { x, .. } => return Some(*x),
        _ => return None,
      })
      .collect::<Vec<Length>>();
  };

  for alignment in ["center", "right"] {
    let footnote = footnote_dx(&pages_with_text_alignment("footnote", Some(alignment)));
    let equation = math_x(&pages_with_text_alignment("equation", Some(alignment)));
    let title = pages_with_text_alignment("title_page", Some(alignment));
    assert!(!footnote.is_empty() && !equation.is_empty(), "比較対象の脚注・数式ブロックがあるはず");

    assert_eq!(footnote, footnote_dx(&pages_with_text_alignment("footnote", None)), "脚注本体（{alignment}）");
    assert_eq!(equation, math_x(&pages_with_text_alignment("equation", None)), "数式ブロック（{alignment}）");
    assert_eq!(
      format!("{:?}", title[0].blocks),
      format!("{:?}", pages_with_text_alignment("title_page", None)[0].blocks),
      "タイトルページ（{alignment}）"
    );
  }
}

/// 本文 `text` を組んだページのダンプを返す。`alignment` が `Some` なら `[text].alignment` をその値にする。
///
/// fixture の版面は行長が約 1200pt あり段落が 1 行に収まる（最終行は両端揃えでも伸びない）ので、左右の余白を
/// 広げて段落を複数行に折り返させる。
fn dump_source(text: &str, alignment: Option<&'static str>) -> String {
  let mut builder = TestProject::builder().source_text(text).style_toml(|table| {
    test_support::set(table, "page", "margin_left", "250mm");
    test_support::set(table, "page", "margin_right", "250mm");
  });
  if let Some(alignment) = alignment {
    builder = builder.style_toml(move |table| test_support::set(table, "text", "alignment", alignment));
  }
  return dump_pages(&builder.build().laid_out().pages);
}

/// 寄せ環境の等価テストの本文。`[text].alignment` に従う要素（複数行の段落・`\\`・揃え未指定の見出し・入れ子の
/// リスト・引用・定理・証明の QED）と、種類で揃えが決まる要素（脚注本体・数式ブロック・コード・表）を並べる。
const FLUSH_BODY: &str = "\\subsection{見出し}

寄せ環境の本体は、style.toml の text.alignment を環境の向きに置き換えた文書と同じに組まれる。複数行に折り返す
だけの長さを持たせ、各行が独立に寄ることと、両端揃えの伸縮が起きないことを確かめる\\footnote{脚注本体は左。}。\\\\
強制改行の後の行も独立に寄る。

\\begin{itemize}
\\item{外側の項目。
\\begin{enumerate}
\\item{入れ子の項目。}
\\end{enumerate}
}
\\end{itemize}

\\begin{quote}
引用の本体。
\\end{quote}

\\begin{theorem}
定理の本体。
\\end{theorem}

\\begin{proof}
証明の本体。
\\end{proof}

\\begin{equation}
a + b = c
\\end{equation}

\\begin{code}
let x = 1;
\\end{code}

\\begin{table}[columns=left right]
\\row{左 & 右}
\\end{table}
";

#[test]
fn flush_environment_matches_text_alignment_of_the_same_direction() {
  let justified = dump_source(FLUSH_BODY, None);

  for (name, alignment) in [
    ("flushleft", "left"),
    ("center", "center"),
    ("flushright", "right"),
  ] {
    let wrapped = dump_source(&format!("\\begin{{{name}}}\n{FLUSH_BODY}\\end{{{name}}}\n"), None);
    let restyled = dump_source(FLUSH_BODY, Some(alignment));

    assert_eq!(wrapped, restyled, "{name} の本体は [text].alignment = \"{alignment}\" の文書と同じに組まれるはず");
    assert_ne!(wrapped, justified, "{name} は既定（両端揃え）の組版を変えるはず");
  }
}

#[test]
fn nested_flush_environment_uses_innermost_direction_and_reverts_after_it() {
  let nested =
    "\\begin{flushright}\n右の段落\n\n\\begin{center}\n中央の段落\n\\end{center}\n\n右へ戻る段落\n\\end{flushright}\n";
  let flat = "\\begin{flushright}\n右の段落\n\\end{flushright}\n\n\\begin{center}\n中央の段落\n\\end{center}\n\n\
              \\begin{flushright}\n右へ戻る段落\n\\end{flushright}\n";
  let plain = "右の段落\n\n中央の段落\n\n右へ戻る段落\n";

  let nested_dump = dump_source(nested, None);

  assert_eq!(nested_dump, dump_source(flat, None), "内側の環境が閉じた後は外側の向きに戻るはず");
  assert_ne!(nested_dump, dump_source(plain, None), "寄せ環境は組版を変えるはず");
}

#[test]
fn empty_flush_environment_adds_no_vertical_space() {
  let with_empty = dump_source("前の段落\n\n\\begin{center}\\end{center}\n\n後の段落\n", None);

  assert_eq!(with_empty, dump_source("前の段落\n\n後の段落\n", None));
}

/// コードブロックの空行が 1 行ぶんの高さを保つことを確認する。
///
/// 空行は内容が空の Atom 1 つになるので、素朴に組むと行の高さ・深さが 0 になり、行送りが
/// `leading.max(前の行の深さ + この行の高さ)` の leading まで縮む（他の行より詰まる）。
/// `typeset::boxing` の strut がこれを防いでいる。
#[test]
fn blank_code_line_keeps_a_full_line_height() {
  // code.sei は空行を含むコードブロックを 2 つ持つ
  let dump = dump_pages_of("code");

  assert!(!dump.contains("height=0.00"), "高さ 0 の行は出ないはず（空行も 1 行ぶんの extent を持つ）");
}

/// 前付けの構成（タイトルページ・目次）を切り替えて組んだ総ページ数を返すテストヘルパ。
///
/// `blank_metadata` が真なら config の `[document]` から title / author / date を取り除く
/// （タイトルページに載せる中身が無い状態）。
fn page_count_with_front_matter(title_page: bool, toc: bool, blank_metadata: bool) -> usize {
  let laid_out = TestProject::builder()
    .sources(&["tests/text/toc.sei"])
    .config_toml(move |table| {
      if blank_metadata && let Some(document) = table.get_mut("document").and_then(toml::Value::as_table_mut) {
        document.remove("title");
        document.remove("author");
        document.remove("date");
      }
    })
    .style_toml(move |table| {
      test_support::set(table, "title_page", "enabled", title_page);
      test_support::set(table, "toc", "enabled", toc);
    })
    .build()
    .laid_out();
  return laid_out.pages.len();
}

#[test]
fn front_matter_adds_no_blank_pages() {
  let body_only = page_count_with_front_matter(false, false, false);

  let title_only = page_count_with_front_matter(true, false, false);
  let toc_only = page_count_with_front_matter(false, true, false);
  let both = page_count_with_front_matter(true, true, false);
  let empty_title_only = page_count_with_front_matter(true, false, true);
  let empty_title_and_toc = page_count_with_front_matter(true, true, true);

  assert_eq!(title_only, body_only + 1, "タイトルページだけなら 1 ページ増える");
  assert!(toc_only > body_only, "目次だけなら 1 ページ以上増える: {toc_only} vs {body_only}");
  assert_eq!(both, toc_only + 1, "両方ならタイトルページ 1 + 目次のページ数");
  assert_eq!(empty_title_only, body_only, "中身の無いタイトルページは白紙ページを作らない");
  assert_eq!(empty_title_and_toc, toc_only, "中身の無いタイトルページは目次の前に白紙ページを作らない");
}

#[test]
fn horizontal_spaces_join_the_following_paragraph() {
  let plain = first_line_runs("body");
  let shifted = first_line_runs(r"\space{5pt}\space{-2pt}body");

  assert_eq!(shifted.len(), plain.len());
  for (actual, expected) in shifted.iter().zip(&plain) {
    assert_eq!(actual.run, expected.run);
    assert_eq!(actual.dx, expected.dx + Length::pt(3.0));
  }
}

#[test]
fn horizontal_space_closes_the_preceding_paragraph() {
  let inline = TestProject::builder().source_text(r"before\space{3pt}after").build();
  let separated = TestProject::builder().source_text("before\n\n\\space{3pt}after").build();

  let inline = dump_pages(&inline.laid_out().pages);
  let separated = dump_pages(&separated.laid_out().pages);

  assert_eq!(inline, separated);
}

#[test]
fn empty_noindent_paragraph_keeps_its_spacing() {
  let build = |source: &str| {
    return TestProject::builder()
      .source_text(source)
      .style_toml(|table| test_support::set(table, "text", "paragraph_spacing", "7pt"))
      .build()
      .laid_out();
  };
  let baseline = |pages: &[Page]| {
    return pages[0]
      .blocks
      .iter()
      .find_map(|block| match block {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .expect("本文の行があるはず");
  };

  let plain = build("body");
  let empty_first = build("\\noindent\n\nbody");

  assert_eq!(baseline(&empty_first.pages), baseline(&plain.pages) + Length::pt(7.0));
}

#[test]
fn index_only_paragraph_keeps_its_marker() {
  let project = TestProject::builder().source_text(r"\noindent\index{term}").build();

  let laid_out = project.laid_out();

  let words: Vec<&str> = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.index_entries.iter().map(|entry| return entry.word.as_str()))
    .collect();
  assert_eq!(words, vec!["term"]);
}

#[test]
fn zero_title_gaps_join_metadata_in_one_paragraph() {
  let project = TestProject::builder()
    .source_text("body")
    .config_toml(|table| {
      test_support::set(table, "document", "title", "T");
      test_support::set(table, "document", "author", "A");
      test_support::set(table, "document", "date", "D");
    })
    .style_toml(|table| {
      test_support::set(table, "title_page", "enabled", true);
      test_support::set(table, "title_page", "title_bottom_margin", "0pt");
      test_support::set(table, "title_page", "author_bottom_margin", "0pt");
    })
    .build();

  let laid_out = project.laid_out();
  let lines = laid_out.pages[0].blocks.iter().filter(|block| matches!(block, PlacedBlock::Line { .. })).count();

  assert_eq!(lines, 1);
  let runs = first_line_parts_of(&project).0;
  assert_eq!(runs.iter().map(|run| return run.run.text.as_str()).collect::<String>(), "TAD");
}

/// 本文 `text` 1 本を serif の書字方向 `direction` で compile し、全ページの `DrawGlyphRun` のグリフ列を返す。
fn glyph_runs_of(text: &str, direction: &'static str) -> Vec<GlyphRun> {
  let compilation = TestProject::builder()
    .source_text(text)
    .config_toml(move |table| {
      let serif = table
        .get_mut("font_configs")
        .and_then(|font_configs| return font_configs.as_table_mut())
        .and_then(|font_configs| return font_configs.get_mut("serif"))
        .and_then(|serif| return serif.as_array_mut())
        .and_then(|candidates| return candidates.first_mut())
        .and_then(|serif| return serif.as_table_mut())
        .expect("fixture config.toml は [[font_configs.serif]] を持つはず");
      serif.insert("direction".to_string(), toml::Value::from(direction));
    })
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("本文 {text:?} の compile は成功するはず: {:?}", failure.into_report()));
  return compilation
    .publication
    .pages()
    .iter()
    .flat_map(|page| return page.ops())
    .filter_map(|op| {
      let PaintOp::DrawGlyphRun { run, .. } = op else {
        return None;
      };
      return Some(run.clone());
    })
    .collect();
}

/// `run` のグリフ範囲がクラスタ単位で元テキストを過不足なく覆うことを検査する。
///
/// 各範囲は空でなく文字境界に乗り、同じ範囲（同じクラスタのグリフ）を除いて重ならず、和がテキスト全体になる。
fn assert_ranges_tile_text(run: &GlyphRun) {
  let mut ranges: Vec<Range<usize>> = run.glyphs.iter().map(|glyph| return glyph.range.clone()).collect();
  for range in &ranges {
    assert!(
      range.start < range.end && range.end <= run.text.len(),
      "範囲 {range:?} はテキスト {:?} の中の空でない範囲のはず",
      run.text
    );
    assert!(
      run.text.is_char_boundary(range.start) && run.text.is_char_boundary(range.end),
      "範囲 {range:?} の両端はテキスト {:?} の文字境界のはず",
      run.text
    );
  }
  ranges.sort_by_key(|range| return (range.start, range.end));
  ranges.dedup();
  let mut covered = 0;
  for range in &ranges {
    assert_eq!(range.start, covered, "クラスタ範囲は隙間も重なりもなく並ぶはず: {ranges:?} / {:?}", run.text);
    covered = range.end;
  }
  assert_eq!(covered, run.text.len(), "クラスタ範囲はテキスト全体を覆うはず: {ranges:?} / {:?}", run.text);
}

#[test]
fn glyph_ranges_tile_text_with_combining_marks() {
  let runs = glyph_runs_of("x a\u{308}\u{301}b y e\u{301}\u{200D}f", "left-to-right");

  for run in &runs {
    assert_ranges_tile_text(run);
  }
  assert!(
    runs
      .iter()
      .any(|run| return run.glyphs.windows(2).any(|pair| return pair[0].range == pair[1].range)),
    "結合文字のクラスタは複数グリフで組まれるはず（テストが複数グリフのクラスタを通っていない）"
  );
}

#[test]
fn glyph_ranges_tile_text_in_right_to_left_runs() {
  // 行幅を超える長さにし、切らずに 1 箱で積む経路でも compile が通ることを見る
  let runs = glyph_runs_of(&"abc def a\u{308}\u{301}b ".repeat(60), "right-to-left");

  for run in &runs {
    assert_ranges_tile_text(run);
  }
  assert!(
    runs
      .iter()
      .any(|run| return run.glyphs.windows(2).any(|pair| return pair[0].range.start > pair[1].range.start)),
    "右から左の run はクラスタ降順で組まれるはず（テストが RTL を通っていない）"
  );
}

#[test]
fn glyph_ranges_tile_text_in_japanese_clusters() {
  let runs = glyph_runs_of("あ」\u{FE00}い。か\u{3099}き「漢\u{E0100}字」", "left-to-right");

  for run in &runs {
    assert_ranges_tile_text(run);
  }
}

/// `vendor/fonts/STIXTwoMath-Regular.ttf`（golden の数式フォント）の MATH 定数の生の値と upem。
///
/// 組版側と独立に MATH を読む。
fn stix_math_constant(constant: MathConstant) -> (i32, u16) {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fonts/STIXTwoMath-Regular.ttf");
  let bytes = fs::read(&path).expect("vendor の STIX Two Math を読めるはず（tools/fetch-test-assets.sh）");
  let font = FontRef::new(&bytes).expect("STIX Two Math を解析できるはず");
  let upem = font.head().expect("head を読めるはず").units_per_em();
  let value = font
    .math()
    .and_then(|math| return math.math_constants())
    .expect("MathConstants を読めるはず")
    .constant(constant);
  return (value, upem);
}

/// 長さの MATH 定数の、`font_size` での長さ（組版側と同じ換算 `font_size × 値 / upem`）。
fn stix_math_length(constant: MathConstant, font_size: Length) -> Length {
  let (value, upem) = stix_math_constant(constant);
  return font_size * (f64::from(value) / f64::from(upem));
}

/// 縮小率の MATH 定数（百分率）を `base` に掛けたフォントサイズ（組版側と同じ換算）。
fn stix_scaled_size(constant: MathConstant, base: Length) -> Length {
  let (percent, _) = stix_math_constant(constant);
  return base * (f64::from(percent) / 100.0);
}

/// 箱の中を先頭から辿り、最初のグリフ列を返す。
fn first_glyph_run(content: &HBoxContent) -> Option<&GlyphRun> {
  return match content {
    HBoxContent::Glyphs(run) => Some(run),
    HBoxContent::Atom(children) => children.iter().find_map(|child| return first_glyph_run(&child.hbox.content)),
    HBoxContent::Rule { .. } => None,
  };
}

/// 括弧の種類すべて（matrix の `delimiter` の 5 種と、`None` は cases）
const DELIMITERS: [Option<&str>; 6] = [
  Some("paren"),
  Some("bracket"),
  Some("brace"),
  Some("bar"),
  Some("dbar"),
  None,
];

/// `rows` 行の表示数式の本文。`delimiter` は matrix の `delimiter` の値で、`None` は cases（左の波括弧だけ）。
fn delimited_source(delimiter: Option<&str>, rows: usize) -> String {
  let body = iter::repeat_n("a & b", rows).collect::<Vec<_>>().join(" \\\\\n");
  return match delimiter {
    Some(delimiter) => format!("\\begin{{matrix}}[delimiter={delimiter}]\n{body}\n\\end{{matrix}}\n"),
    None => format!("\\begin{{cases}}\n{body}\n\\end{{cases}}\n"),
  };
}

/// 区切り括弧で包んだ表示数式の、本体グリッドの位置と寸法
struct DelimitedGrid {
  /// ベースラインからの縦位置（正で上）
  dy: Length,
  /// 高さ
  height: Length,
  /// 深さ
  depth: Length,
  /// セルのフォントサイズ（数式本体のフォントサイズ）
  font_size: Length,
}

/// 区切り括弧 1 つの位置・幅とグリフ列
struct PlacedDelimiter {
  /// ベースラインからの縦位置（正で上）
  dy: Length,
  /// 送り幅
  width: Length,
  /// グリフ列
  run: GlyphRun,
}

/// 区切り括弧で包んだ表示数式 1 つの測定値
struct DelimitedBlock {
  /// 包み直した全体の高さ
  height: Length,
  /// 包み直した全体の深さ
  depth: Length,
  /// 本体グリッド
  grid: DelimitedGrid,
  /// 区切り括弧（左から順）
  delimiters: Vec<PlacedDelimiter>,
}

/// 本文 `source` を組版し、最初の表示数式ブロックを測る。
fn measure_delimited_block(source: &str) -> DelimitedBlock {
  let laid_out = TestProject::builder().source_text(source).build().laid_out();
  let body = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::MathBlock { body, .. } => return Some(body),
      _ => return None,
    })
    .expect("表示数式ブロックが 1 つあるはず");
  let HBoxContent::Atom(children) = &body.content else {
    panic!("区切り括弧で包んだ本体は Atom のはず");
  };
  // 子は [左括弧, グリッド, 右括弧（あれば）] の順
  let grid = &children[1];
  let delimiters = children
    .iter()
    .enumerate()
    .filter(|&(index, _)| return index != 1)
    .map(|(_, child)| {
      let HBoxContent::Glyphs(run) = &child.hbox.content else {
        panic!("区切り括弧はグリフ列 1 本のはず");
      };
      return PlacedDelimiter {
        dy: child.dy,
        width: child.hbox.width,
        run: run.clone(),
      };
    })
    .collect();
  return DelimitedBlock {
    height: body.height,
    depth: body.depth,
    grid: DelimitedGrid {
      dy: grid.dy,
      height: grid.hbox.height,
      depth: grid.hbox.depth,
      font_size: first_glyph_run(&grid.hbox.content).expect("グリッドにはセルのグリフがあるはず").font_size,
    },
    delimiters,
  };
}

/// STIX Two Math のグリフのインクの上端（ベースライン基準・上が正）と高さを、フォント単位で組版側と独立に読む。
fn stix_glyph_ink(gid: u32) -> (f64, f64) {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fonts/STIXTwoMath-Regular.ttf");
  let bytes = fs::read(&path).expect("vendor の STIX Two Math を読めるはず（tools/fetch-test-assets.sh）");
  let font = Font::new(bytes, 0).expect("STIX Two Math は sfnt として読めるはず");
  let extents = font
    .glyph_metrics()
    .extents(GlyphId::new(gid))
    .expect("テストが測る STIX のグリフはインクを読めるはず");
  return (f64::from(extents.y_bearing), f64::from(extents.height));
}

/// グリフ列のインクの上端と下端（グリフ列のベースライン基準・上が正）を、組版側と独立に STIX Two Math から測る。
fn stix_run_ink(run: &GlyphRun) -> (Length, Length) {
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  let to_length = |units: f64| return run.font_size * (units / f64::from(upem));
  return run
    .glyphs
    .iter()
    .map(|glyph| {
      let (y_bearing, height) = stix_glyph_ink(glyph.gid);
      let top = y_bearing + f64::from(glyph.y_offset);
      return (to_length(top), to_length(top - height));
    })
    .reduce(|(top, bottom), (other_top, other_bottom)| return (top.max(other_top), bottom.min(other_bottom)))
    .expect("区切り括弧は 1 つ以上のグリフを持つはず");
}

/// STIX Two Math のグリフ `gid` のインクの上端と下端の、`font_size` での長さ（グリフ自身のベースライン基準・上が正。
/// 符号は丸めない。組版側の `Shaper::math_glyph_ink` と同じ換算）。
fn stix_glyph_edges(gid: u32, font_size: Length) -> (Length, Length) {
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  let to_length = |units: f64| return font_size * (units / f64::from(upem));
  let (y_bearing, height) = stix_glyph_ink(gid);
  return (to_length(y_bearing), to_length(y_bearing - height));
}

/// `vendor/fonts/STIXTwoMath-Regular.ttf` を組版側と独立に開く。
fn stix_math_font() -> Font {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fonts/STIXTwoMath-Regular.ttf");
  let bytes = fs::read(&path).expect("vendor の STIX Two Math を読めるはず（tools/fetch-test-assets.sh）");
  return Font::new(bytes, 0).expect("STIX Two Math は sfnt として読めるはず");
}

/// STIX Two Math のグリフ `gid` の送り幅（フォント単位）。
fn stix_advance(gid: u32) -> i32 {
  #[expect(clippy::cast_possible_truncation, reason = "STIX Two Math の送り幅は整数のフォント単位")]
  let advance = stix_math_font().glyph_metrics().h_advance(GlyphId::new(gid)) as i32;
  return advance;
}

/// STIX Two Math のグリフ `gid` のイタリック補正（フォント単位。登録が無ければ 0）。
fn stix_italics_correction(gid: u32) -> i32 {
  let font = stix_math_font();
  let info = font
    .tables()
    .math()
    .and_then(|math| return math.math_glyph_info())
    .expect("MathGlyphInfo を読めるはず");
  return info
    .math_italics_correction_info()
    .expect("STIX Two Math は MathItalicsCorrectionInfo を持つはず")
    .expect("MathItalicsCorrectionInfo を読めるはず")
    .correction(GlyphId::new(gid))
    .unwrap_or(0);
}

/// STIX Two Math のフォント単位 `units` の、`font_size` での長さ（組版側と同じ換算）。
fn stix_units(units: i32, font_size: Length) -> Length {
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  return font_size * (f64::from(units) / f64::from(upem));
}

/// STIX Two Math のグリフ `gid` の `corner` の math kern の、フォント単位の高さ `height` での値（表が無ければ 0）。
fn stix_math_kern(gid: u32, corner: MathKernCorner, height: i32) -> i32 {
  return math_kern_in(&stix_math_bytes(), gid, corner, height);
}

/// 数式フォント `font` のグリフ `gid` の `corner` の math kern の、フォント単位の高さ `height` での値（表が無ければ 0）。
fn math_kern_in(font: &[u8], gid: u32, corner: MathKernCorner, height: i32) -> i32 {
  let info = FontRef::new(font)
    .and_then(|font| return font.math())
    .and_then(|math| return math.math_glyph_info())
    .expect("MathGlyphInfo を読めるはず");
  let Some(kern_info) = info.math_kern_info() else {
    return 0;
  };
  return kern_info
    .expect("MathKernInfo を読めるはず")
    .kern(GlyphId::new(gid), corner)
    .and_then(|kern| return kern.kerning(height))
    .unwrap_or(0);
}

/// fixture の config.toml が数式フォントに指す STIX Two Math（ワークスペース相対）
const STIX_MATH_PATH: &str = "vendor/fonts/STIXTwoMath-Regular.ttf";

/// `vendor/fonts/STIXTwoMath-Regular.ttf` のバイト列。
fn stix_math_bytes() -> Vec<u8> {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(STIX_MATH_PATH);
  return fs::read(&path).expect("vendor の STIX Two Math を読めるはず（tools/fetch-test-assets.sh）");
}

/// `bytes` の位置 `at` から読んだビッグエンディアンの u16
fn read_be16(bytes: &[u8], at: usize) -> usize { return usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]])); }

/// STIX Two Math の MATH を書き換えたフォントのバイト列
///
/// `MathKernInfo` を `kerns`（gid の昇順。各要素は gid・右上の表・右下の表）だけを持つ表に置き換え、
/// `display_operator_min_height` が `Some` なら `DisplayOperatorMinHeight` も書き換える。表はどれも境目の高さ 1 つで
/// 2 帯に分かれ、`[境目の高さ, 境目より下の kern, 境目から上の kern]`（フォント単位）で書く。
fn stix_with_math_kerns(kerns: &[(u32, [i16; 3], [i16; 3])], display_operator_min_height: Option<u16>) -> Vec<u8> {
  return stix_with_math(|math| {
    if let Some(height) = display_operator_min_height {
      // MathConstants の 4 番目（ScriptPercentScaleDown・ScriptScriptPercentScaleDown・DelimitedSubFormulaMinHeight の次）
      let constants = read_be16(math, 4);
      math[constants + 6..constants + 8].copy_from_slice(&height.to_be_bytes());
    }
    // MathGlyphInfo の 4 番目のオフセットが MathKernInfo
    append_math_glyph_info_subtable(math, 6, &math_kern_info(kerns));
  });
}

/// 境目を `heights`（フォント単位の 2 つの高さ）の中点に置き、高さ `kept` が入る帯の kern を −30・もう一方の帯を −120 と
/// した表（[`stix_with_math_kerns`] の `[境目の高さ, 境目より下の kern, 境目から上の kern]`）
///
/// 補正の高さの一方が `kept`、もう一方が `heights` のどちらかのとき、2 つの高さで引いた kern の小さい方は、`kept` と
/// 同じ帯の高さなら −30、反対の帯なら −120 になる — `heights` のどちらで測ったかが kern の違いとして残る。
fn kern_table_splitting(heights: [i32; 2], kept: i32) -> [i16; 3] {
  let border = i32::midpoint(heights[0], heights[1]);
  let border16 = i16::try_from(border).unwrap();
  return if kept < border {
    [border16, -30, -120]
  } else {
    [border16, -120, -30]
  };
}

/// STIX Two Math の MATH の `MathItalicsCorrectionInfo` を `corrections`（gid の昇順。各要素は gid とフォント単位の補正）
/// だけを持つ表に、`MathKernInfo` を空の表に置き換えたフォントのバイト列
fn stix_with_italics_corrections(corrections: &[(u32, i16)]) -> Vec<u8> {
  return stix_with_corrections_and_kerns(corrections, &[]);
}

/// STIX Two Math の MATH の `MathItalicsCorrectionInfo` を `corrections` だけを持つ表に、`MathKernInfo` を `kerns` だけを
/// 持つ表に置き換えたフォントのバイト列（表の書き方は [`stix_with_italics_corrections`] と [`stix_with_math_kerns`] と同じ）
fn stix_with_corrections_and_kerns(corrections: &[(u32, i16)], kerns: &[(u32, [i16; 3], [i16; 3])]) -> Vec<u8> {
  return stix_with_math(|math| {
    // MathGlyphInfo の 1 番目のオフセットが MathItalicsCorrectionInfo、4 番目が MathKernInfo
    append_math_glyph_info_subtable(math, 0, &math_italics_correction_info(corrections));
    append_math_glyph_info_subtable(math, 6, &math_kern_info(kerns));
  });
}

/// MATH `math` の末尾に `subtable` を足し、`MathGlyphInfo` の位置 `field` のオフセット（Offset16）をそこへ向ける
fn append_math_glyph_info_subtable(math: &mut Vec<u8>, field: usize, subtable: &[u8]) {
  let glyph_info = read_be16(math, 6);
  let offset = u16::try_from(math.len() - glyph_info).expect("STIX の MATH の大きさなら Offset16 に収まるはず");
  math[glyph_info + field..glyph_info + field + 2].copy_from_slice(&offset.to_be_bytes());
  math.extend_from_slice(subtable);
}

/// STIX Two Math の MATH を `edit` で書き換えたフォントのバイト列
///
/// 新しい MATH はファイルの末尾に足してテーブルレコードの位置と長さだけを書き換える（読込側はチェックサムを検証しない）。
fn stix_with_math(edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
  let mut font = stix_math_bytes();
  let read32 = |bytes: &[u8], at: usize| {
    return usize::try_from(u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])).unwrap();
  };
  let record = (0..read_be16(&font, 4))
    .map(|index| return 12 + 16 * index)
    .find(|&record| return &font[record..record + 4] == b"MATH")
    .expect("STIX Two Math は MATH を持つはず");
  let (offset, length) = (read32(&font, record + 8), read32(&font, record + 12));
  let mut math = font[offset..offset + length].to_vec();
  edit(&mut math);
  while !font.len().is_multiple_of(4) {
    font.push(0);
  }
  let math_offset = u32::try_from(font.len()).unwrap();
  let math_length = u32::try_from(math.len()).unwrap();
  font[record + 8..record + 12].copy_from_slice(&math_offset.to_be_bytes());
  font[record + 12..record + 16].copy_from_slice(&math_length.to_be_bytes());
  font.extend(math);
  return font;
}

/// `kerns`（gid の昇順）の右上・右下の表だけを持つ `MathKernInfo` のバイト列（表の形は [`stix_with_math_kerns`] と同じ）
fn math_kern_info(kerns: &[(u32, [i16; 3], [i16; 3])]) -> Vec<u8> {
  let count = u16::try_from(kerns.len()).unwrap();
  // ヘッダ 4 バイト・レコード 8 バイト × n・Coverage（format 1）4 + 2n バイトの後に、グリフごとに右上・右下の MathKern
  // （件数 2 バイト + 境目 1 つと kern 2 つの MathValueRecord 4 バイト × 3 = 14 バイト）を並べる
  let coverage = 4 + 8 * kerns.len();
  let first_kern = coverage + 4 + 2 * kerns.len();
  let offset16 = |at: usize| return u16::try_from(at).unwrap().to_be_bytes();
  let mut bytes = Vec::new();
  bytes.extend(offset16(coverage));
  bytes.extend(count.to_be_bytes());
  for index in 0..kerns.len() {
    let top_right = first_kern + 28 * index;
    // TopRight / TopLeft / BottomRight / BottomLeft
    for offset in [top_right, 0, top_right + 14, 0] {
      bytes.extend(offset16(offset));
    }
  }
  bytes.extend(1u16.to_be_bytes());
  bytes.extend(count.to_be_bytes());
  for (gid, _, _) in kerns {
    bytes.extend(u16::try_from(*gid).unwrap().to_be_bytes());
  }
  for (_, top_right, bottom_right) in kerns {
    for [height, below, above] in [*top_right, *bottom_right] {
      bytes.extend(1u16.to_be_bytes());
      for value in [height, below, above] {
        bytes.extend(value.to_be_bytes());
        // Device テーブルなし
        bytes.extend(0u16.to_be_bytes());
      }
    }
  }
  return bytes;
}

/// `corrections`（gid の昇順）だけを持つ `MathItalicsCorrectionInfo` のバイト列
fn math_italics_correction_info(corrections: &[(u32, i16)]) -> Vec<u8> {
  let count = u16::try_from(corrections.len()).unwrap();
  // ヘッダ 4 バイト・MathValueRecord 4 バイト × n の後に Coverage（format 1）
  let coverage = u16::try_from(4 + 4 * corrections.len()).unwrap();
  let mut bytes = Vec::new();
  bytes.extend(coverage.to_be_bytes());
  bytes.extend(count.to_be_bytes());
  for (_, correction) in corrections {
    bytes.extend(correction.to_be_bytes());
    // Device テーブルなし
    bytes.extend(0u16.to_be_bytes());
  }
  bytes.extend(1u16.to_be_bytes());
  bytes.extend(count.to_be_bytes());
  for (gid, _) in corrections {
    bytes.extend(u16::try_from(*gid).unwrap().to_be_bytes());
  }
  return bytes;
}

/// 長さ `length` の、`font_size` でのフォント単位（組版側と同じ四捨五入）。
fn stix_height_units(length: Length, font_size: Length) -> i32 {
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  #[expect(clippy::cast_possible_truncation, reason = "数式 1 つの高さのフォント単位で i32 に収まる")]
  let units = (length.ratio(font_size) * f64::from(upem)).round() as i32;
  return units;
}

/// 1 グリフのグリフ列の、そのグリフの (gid, 送り幅)。
fn sole_glyph(line_run: &LineRun) -> (u32, i32) {
  let [glyph] = line_run.run.glyphs.as_slice() else {
    panic!("{:?} は 1 グリフのはず", line_run.run.text);
  };
  return (glyph.gid, glyph.x_advance);
}

/// 数学用イタリックの 𝑓（U+1D453）
const MATH_F: &str = "\u{1D453}";

/// 数学用イタリックの 𝑦（U+1D466）
const MATH_Y: &str = "\u{1D466}";

/// 数学用イタリックの 𝑎（U+1D44E）
const MATH_A: &str = "\u{1D44E}";

/// 数学用イタリックの 𝑏（U+1D44F）
const MATH_B: &str = "\u{1D44F}";

/// 数学用イタリックの 𝑑（U+1D451）
const MATH_D: &str = "\u{1D451}";

/// 分数の左右それぞれのアキ（組版側の `FRACTION_PADDING` と同じ 0.75pt）
const FRACTION_PADDING: Length = Length::from_sp(49_152);

#[test]
fn delimiters_center_on_the_math_axis_at_the_body_font_size() {
  for delimiter in DELIMITERS {
    for rows in [1, 2, 6] {
      let source = delimited_source(delimiter, rows);
      let block = measure_delimited_block(&source);

      let axis = stix_math_length(MathConstant::AxisHeight, block.grid.font_size);
      assert_eq!(
        block.grid.dy + (block.grid.height - block.grid.depth) / 2.0,
        axis,
        "グリッドの縦中央が数式軸に載るはず: {source}"
      );
      assert_eq!(block.delimiters.len(), if delimiter.is_some() { 2 } else { 1 }, "{source}");
      for placed in &block.delimiters {
        assert_eq!(placed.run.font_size, block.grid.font_size, "括弧はフォントサイズを変えずに伸ばすはず: {source}");
        let (top, bottom) = stix_run_ink(&placed.run);
        let center = placed.dy + (top + bottom) / 2.0;
        assert!(
          (center - axis).abs() <= Length::from_sp(1),
          "括弧のインクの縦中央 {center:?} が数式軸 {axis:?} に載るはず: {source}"
        );
      }
    }
  }
}

/// 数学用イタリックの 𝐴（U+1D434）
const MATH_CAPITAL_A: &str = "\u{1D434}";

#[test]
fn embedded_matrix_centers_on_the_math_axis_beside_its_left_side() {
  let (runs, _) =
    display_parts("\\begin{equation}\nA = \\begin{matrix}[delimiter=paren]a \\\\ b\\end{matrix}\n\\end{equation}\n");

  let left_side = run_with_text(&runs, MATH_CAPITAL_A);
  assert_eq!(left_side.dy, Length::ZERO, "左辺は数式のベースラインに載る");
  let size = left_side.run.font_size;
  let axis = stix_math_length(MathConstant::AxisHeight, size);
  for text in ["(", ")"] {
    let delimiter = run_with_text(&runs, text);
    assert_eq!(delimiter.run.font_size, size, "括弧はフォントサイズを変えずに伸ばすはず");
    let (top, bottom) = stix_run_ink(&delimiter.run);
    let center = delimiter.dy + (top + bottom) / 2.0;
    assert!(
      (center - axis).abs() <= Length::from_sp(1),
      "括弧のインクの縦中央 {center:?} が数式軸 {axis:?} に載るはず"
    );
  }
  let first_row = run_with_text(&runs, "\u{1D44E}");
  let second_row = run_with_text(&runs, "\u{1D44F}");
  assert!(first_row.dy > axis, "1 行目は数式軸より上: {:?}", first_row.dy);
  assert!(second_row.dy < Length::ZERO, "2 行目はベースラインより下: {:?}", second_row.dy);
}

#[test]
fn embedded_matrix_delimiters_match_the_standalone_block() {
  let standalone = measure_delimited_block(&delimited_source(Some("paren"), 2));

  let (runs, _) = display_parts(
    "\\begin{equation}\n\\begin{matrix}[delimiter=paren]a & b \\\\ a & b\\end{matrix}\n\\end{equation}\n",
  );

  for (delimiter, text) in standalone.delimiters.iter().zip(["(", ")"]) {
    let embedded = run_with_text(&runs, text);
    let gids = |run: &GlyphRun| return run.glyphs.iter().map(|glyph| return glyph.gid).collect::<Vec<_>>();
    assert_eq!(gids(&embedded.run), gids(&delimiter.run), "同じ中身なら独立ブロックと同じ字形に伸びるはず: {text}");
  }
}

#[test]
fn embedded_matrix_in_a_subscript_takes_the_script_size() {
  let runs = first_line_runs("$x_{\\begin{matrix}[delimiter=paren]i \\\\ j\\end{matrix}}$\n");

  let size = run_with_text(&runs, MATH_X).run.font_size;
  let script = stix_scaled_size(MathConstant::ScriptPercentScaleDown, size);
  for text in [MATH_I, "\u{1D457}", "(", ")"] {
    assert_eq!(run_with_text(&runs, text).run.font_size, script, "添字の行列は script 段の大きさ: {text}");
  }
}

#[test]
fn delimiters_cover_the_grid_and_stay_inside_the_block() {
  for delimiter in DELIMITERS {
    for rows in [1, 2, 3, 6, 30] {
      let source = delimited_source(delimiter, rows);
      let block = measure_delimited_block(&source);

      let grid_total = block.grid.height + block.grid.depth;
      for placed in &block.delimiters {
        let (top, bottom) = stix_run_ink(&placed.run);
        // size variant は advanceMeasurement で選ぶので、インクの高さはそれより 0.01em 未満だけ短いことがある
        assert!(
          top - bottom + block.grid.font_size * 0.01 >= grid_total,
          "括弧のインクの高さ {:?} がグリッドの高さ + 深さ {grid_total:?} を覆うはず: {source}",
          top - bottom
        );
        assert!(
          block.height + Length::from_sp(1) >= placed.dy + top,
          "包み直した箱の高さは括弧のインクの上端を含むはず: {source}"
        );
        assert!(
          block.depth + Length::from_sp(1) >= -(placed.dy + bottom),
          "包み直した箱の深さは括弧のインクの下端を含むはず: {source}"
        );
      }
    }
  }
}

#[test]
fn tall_delimiters_grow_only_vertically() {
  for delimiter in DELIMITERS {
    let short = measure_delimited_block(&delimited_source(delimiter, 6));
    let tall = measure_delimited_block(&delimited_source(delimiter, 12));

    for (short, tall) in short.delimiters.iter().zip(&tall.delimiters) {
      assert!(
        short.run.glyphs.len() > 1 && tall.run.glyphs.len() > 1,
        "6 行・12 行は STIX の最大の size variant を超え、glyph assembly で組むはず: {delimiter:?}"
      );
      assert_eq!(short.width, tall.width, "括弧の幅は行数で変わらないはず: {delimiter:?}");
      let (short_top, short_bottom) = stix_run_ink(&short.run);
      let (tall_top, tall_bottom) = stix_run_ink(&tall.run);
      assert!(tall_top - tall_bottom > short_top - short_bottom, "括弧は縦には伸びるはず: {delimiter:?}");
    }
  }
}

#[test]
fn assembled_delimiter_is_one_character_of_text() {
  for delimiter in DELIMITERS {
    let block = measure_delimited_block(&delimited_source(delimiter, 6));

    for placed in &block.delimiters {
      let whole = 0..placed.run.text.len();
      assert_eq!(placed.run.text.chars().count(), 1, "括弧のグリフ列のテキストは括弧 1 字のはず");
      assert!(
        placed.run.glyphs.iter().all(|glyph| return glyph.range == whole),
        "glyph assembly の全パーツは括弧 1 字のクラスタに属し、PDF のテキストとしては 1 字になるはず: {:?}",
        placed.run.text
      );
    }
  }
}

#[test]
fn assembled_delimiter_parts_stack_bottom_to_top_with_the_width_on_the_last_part() {
  for delimiter in DELIMITERS {
    let block = measure_delimited_block(&delimited_source(delimiter, 6));

    for placed in &block.delimiters {
      let glyphs = &placed.run.glyphs;
      assert!(glyphs.len() > 1, "6 行は glyph assembly で組むはず: {delimiter:?}");
      // 各パーツのインクの下端と上端（フォント単位）
      let inks: Vec<(f64, f64)> = glyphs
        .iter()
        .map(|glyph| {
          let (y_bearing, height) = stix_glyph_ink(glyph.gid);
          let top = y_bearing + f64::from(glyph.y_offset);
          return (top - height, top);
        })
        .collect();
      for (index, pair) in inks.windows(2).enumerate() {
        let ((bottom, top), (next_bottom, _)) = (pair[0], pair[1]);
        assert!(next_bottom > bottom, "パーツは下から上へ積むはず（{index} 番目の次）: {delimiter:?}");
        assert!(next_bottom < top, "隣り合うパーツのインクは重なるはず（{index} 番目の次）: {delimiter:?}");
      }
      let (last, rest) = glyphs.split_last().expect("1 つ以上のグリフがあるはず");
      assert!(
        rest.iter().all(|glyph| return glyph.x_advance == 0),
        "最後以外のパーツは送り幅を持たないはず: {delimiter:?}"
      );
      assert!(last.x_advance > 0, "括弧の幅は最後のパーツが持つはず: {delimiter:?}");
    }
  }
}

/// 行の中のグリフ列 1 本と、その位置（入れ子の Atom を辿って足した値）
struct LineRun {
  /// 行頭からの水平位置
  dx: Length,
  /// ベースラインからの縦位置（正で上）
  dy: Length,
  /// 送り幅
  width: Length,
  /// グリフ列
  run: GlyphRun,
}

/// 箱の中身を辿り、グリフ列を (`dx`, `dy`) だけずらした位置で `out` へ出現順に積む。
fn collect_line_runs(content: &HBoxContent, width: Length, dx: Length, dy: Length, out: &mut Vec<LineRun>) {
  match content {
    HBoxContent::Glyphs(run) => out.push(LineRun {
      dx,
      dy,
      width,
      run: run.clone(),
    }),
    HBoxContent::Atom(children) => {
      for child in children {
        collect_line_runs(&child.hbox.content, child.hbox.width, dx + child.dx, dy + child.dy, out);
      }
    },
    HBoxContent::Rule { .. } => {},
  }
}

/// 行・数式ブロックの中の罫 1 本と、その位置（入れ子の Atom を辿って足した値）
struct PlacedRule {
  /// 左端の水平位置
  dx: Length,
  /// 下端の縦位置（ベースライン基準・上が正）
  bottom: Length,
  /// 上端の縦位置（ベースライン基準・上が正）
  top: Length,
  /// 幅
  width: Length,
}

/// Atom の子を辿り、罫を (`dx`, `dy`) だけずらした位置で `out` へ出現順に積む。
fn collect_rules(content: &HBoxContent, dx: Length, dy: Length, out: &mut Vec<PlacedRule>) {
  let HBoxContent::Atom(children) = content else {
    return;
  };
  for child in children {
    let (x, y) = (dx + child.dx, dy + child.dy);
    if matches!(child.hbox.content, HBoxContent::Rule { .. }) {
      out.push(PlacedRule {
        dx: x,
        bottom: y - child.hbox.depth,
        top: y + child.hbox.height,
        width: child.hbox.width,
      });
    }
    collect_rules(&child.hbox.content, x, y, out);
  }
}

/// 本文 `source` を組版し、最初の行のグリフ列と罫を出現順に返す。
fn first_line_parts(source: &str) -> (Vec<LineRun>, Vec<PlacedRule>) {
  return first_line_parts_of(&TestProject::builder().source_text(source).build());
}

/// `project` を組版し、最初の行のグリフ列と罫を出現順に返す。
fn first_line_parts_of(project: &TestProject) -> (Vec<LineRun>, Vec<PlacedRule>) {
  let laid_out = project.laid_out();
  let line = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::Line { line, .. } => return Some(line),
      _ => return None,
    })
    .expect("本文の行が 1 つはあるはず");
  let mut runs = Vec::new();
  let mut rules = Vec::new();
  for placed in &line.boxes {
    collect_line_runs(&placed.hbox.content, placed.hbox.width, placed.dx, placed.dy, &mut runs);
    collect_rules(&placed.hbox.content, placed.dx, placed.dy, &mut rules);
  }
  return (runs, rules);
}

/// 本文 `source` を組版し、最初の行のグリフ列を出現順に返す。
fn first_line_runs(source: &str) -> Vec<LineRun> { return first_line_parts(source).0; }

/// 数式フォントを `font`（STIX Two Math を書き換えたバイト列）にして本文 `source` を組版し、最初の行のグリフ列を出現順に返す。
fn first_line_runs_with_math_font(source: &str, font: Vec<u8>) -> Vec<LineRun> {
  return first_line_parts_of(&TestProject::builder().source_text(source).font_bytes(STIX_MATH_PATH, font).build()).0;
}

/// 本文 `source` を組版し、最初の表示数式ブロックの本体のグリフ列と罫を、本体のベースライン基準で出現順に返す。
fn display_parts(source: &str) -> (Vec<LineRun>, Vec<PlacedRule>) {
  return display_parts_of(&TestProject::builder().source_text(source).build());
}

/// `project` を組版し、最初の表示数式ブロックの本体のグリフ列と罫を、本体のベースライン基準で出現順に返す。
fn display_parts_of(project: &TestProject) -> (Vec<LineRun>, Vec<PlacedRule>) {
  let laid_out = project.laid_out();
  let body = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::MathBlock { body, .. } => return Some(body),
      _ => return None,
    })
    .expect("表示数式ブロックが 1 つあるはず");
  let mut runs = Vec::new();
  let mut rules = Vec::new();
  collect_line_runs(&body.content, body.width, Length::ZERO, Length::ZERO, &mut runs);
  collect_rules(&body.content, Length::ZERO, Length::ZERO, &mut rules);
  return (runs, rules);
}

/// グリフ列のインクの高さと深さ（どちらも 0 以上。グリフ列のベースライン基準）。
fn stix_ink_extent(line_run: &LineRun) -> (Length, Length) {
  let (top, bottom) = stix_run_ink(&line_run.run);
  return (top.max(Length::ZERO), (-bottom).max(Length::ZERO));
}

/// 分数の段のフォントサイズ `size` で、インクの深さ `depth` の分子を上げる量（MathML Core §3.3.2.1）。
fn expected_numerator_shift(size: Length, display: bool, depth: Length) -> Length {
  let (shift_up, gap_min) = if display {
    (MathConstant::FractionNumeratorDisplayStyleShiftUp, MathConstant::FractionNumDisplayStyleGapMin)
  } else {
    (MathConstant::FractionNumeratorShiftUp, MathConstant::FractionNumeratorGapMin)
  };
  let thickness = stix_math_length(MathConstant::FractionRuleThickness, size);
  return stix_math_length(shift_up, size)
    .max(stix_math_length(MathConstant::AxisHeight, size) + thickness / 2.0 + stix_math_length(gap_min, size) + depth);
}

/// 基底の段のフォントサイズ `size` で、インクの高さ `base_height` の基底に付く、インクの深さ `sup_depth` の上付きを
/// 上げる量（組版側の `ScriptConstants::superscript_shift` と同じ 3 規則の最大）。
fn expected_superscript_shift(size: Length, cramped: bool, base_height: Length, sup_depth: Length) -> Length {
  let standard = if cramped {
    MathConstant::SuperscriptShiftUpCramped
  } else {
    MathConstant::SuperscriptShiftUp
  };
  return stix_math_length(standard, size)
    .max(base_height - stix_math_length(MathConstant::SuperscriptBaselineDropMax, size))
    .max(stix_math_length(MathConstant::SuperscriptBottomMin, size) + sup_depth);
}

/// 分数の段のフォントサイズ `size` で、インクの高さ `height` の分母を下げる量（MathML Core §3.3.2.1）。
fn expected_denominator_shift(size: Length, display: bool, height: Length) -> Length {
  let (shift_down, gap_min) = if display {
    (
      MathConstant::FractionDenominatorDisplayStyleShiftDown,
      MathConstant::FractionDenomDisplayStyleGapMin,
    )
  } else {
    (MathConstant::FractionDenominatorShiftDown, MathConstant::FractionDenominatorGapMin)
  };
  let thickness = stix_math_length(MathConstant::FractionRuleThickness, size);
  return stix_math_length(shift_down, size).max(
    thickness / 2.0 + stix_math_length(gap_min, size) + height - stix_math_length(MathConstant::AxisHeight, size),
  );
}

/// `runs` からテキストが `text` の最初のグリフ列を返す。
fn run_with_text<'a>(runs: &'a [LineRun], text: &str) -> &'a LineRun {
  return runs
    .iter()
    .find(|line_run| return line_run.run.text == text)
    .unwrap_or_else(|| panic!("テキスト {text:?} のグリフ列があるはず"));
}

/// `source` を組版した最初の行で、数式の 𝑦 のグリフ列の水平位置
fn math_y_position(source: &str) -> Length { return run_with_text(&first_line_runs(source), "\u{1D466}").dx; }

#[test]
fn prose_keeps_spaces_at_their_natural_width() {
  let tight = math_y_position("$x\\text{a}y$\n");
  let leading = math_y_position("$x\\text{ a}y$\n");
  let both = math_y_position("$x\\text{ a }y$\n");

  let one_space = leading - tight;
  assert!(one_space > Length::ZERO, "先頭の空白は本文の語間空白の幅を持つ");
  assert!(
    ((both - tight) - (one_space + one_space)).abs().sp() <= 1,
    "先頭・末尾の空白はどちらも伸縮しない自然幅で残る: {} vs {one_space}",
    both - tight
  );
}

#[test]
fn prose_puts_ja_latin_aki_by_punctuation_spacing() {
  let gap = |punctuation_spacing: bool| {
    let project = TestProject::builder()
      .source_text("$\\text{値x}$\n")
      .style_toml(move |table| test_support::set(table, "text", "punctuation_spacing", punctuation_spacing))
      .build();
    let runs = first_line_parts_of(&project).0;
    let kanji = run_with_text(&runs, "値");
    let latin = run_with_text(&runs, "x");
    return latin.dx - (kanji.dx + kanji.width);
  };

  assert_eq!(gap(false), Length::ZERO, "アキ調整を切った文書では文章の中にも入れない");
  assert!(
    (gap(true) - Length::pt(3.0)).abs().sp() <= 1,
    "本文と同じく四分アキ（12pt の 1/4）を自然幅で入れる: {}",
    gap(true)
  );
}

#[test]
fn prose_in_a_subscript_takes_the_script_size_in_the_body_font() {
  let runs = first_line_runs("$x_{i\\text{if}}$\n");

  let index = run_with_text(&runs, "\u{1D456}");
  let prose = run_with_text(&runs, "if");
  assert_eq!(prose.run.face, FontFace::primary(FontType::Serif), "本文の欧文書体で組む");
  assert_eq!(prose.run.font_size, index.run.font_size, "添字の段の大きさ");
}

/// 本文 `source` を `punctuation_spacing` で組んだ最初の行のグリフ列を、テキストと隣どうしのアキ（pt・小数 2 桁）を
/// 交互に並べた 1 行の文字列にする（例: `𝑥 [6.00] （`）
fn line_gaps(source: &str, punctuation_spacing: bool) -> String {
  let project = TestProject::builder()
    .source_text(source)
    .style_toml(move |table| test_support::set(table, "text", "punctuation_spacing", punctuation_spacing))
    .build();
  let runs = first_line_parts_of(&project).0;
  let mut parts = Vec::new();
  for (index, line_run) in runs.iter().enumerate() {
    if let Some(previous) = index.checked_sub(1).map(|previous| return &runs[previous]) {
      parts.push(format!("[{:.2}]", (line_run.dx - (previous.dx + previous.width)).to_pt()));
    }
    parts.push(line_run.run.text.clone());
  }
  return parts.join(" ");
}

/// 本文 `source` を既定のスタイルで組んだ最初の行で、テキストが `text` の最初のグリフ列とその直前のグリフ列の間のアキ
fn gap_before(source: &str, text: &str) -> Length {
  let runs = first_line_runs(source);
  let index = runs
    .iter()
    .position(|line_run| return line_run.run.text == text)
    .unwrap_or_else(|| panic!("テキスト {text:?} のグリフ列があるはず"));
  let previous = &runs[index - 1];
  return runs[index].dx - (previous.dx + previous.width);
}

/// 本文 `source` を組んだ最初のページの各行の（行頭の箱の水平位置, 行の実効幅）
fn body_line_edges(source: &str) -> Vec<(Length, Length)> {
  let laid_out = TestProject::builder().source_text(source).build().laid_out();
  return laid_out.pages[0]
    .blocks
    .iter()
    .filter_map(|block| match block {
      PlacedBlock::Line { line, .. } => {
        return Some((line.boxes[0].dx, line.width().expect("テストが組む長さは値域内")));
      },
      _ => return None,
    })
    .collect();
}

/// アキ調整を切った組版の `line_gaps` で、どの境界のアキも 0 か
fn all_gaps_zero(gaps: &str) -> bool { return gaps.split(" [").skip(1).all(|part| return part.starts_with("0.00]")); }

#[test]
fn punctuation_next_to_inline_math_gets_the_same_aki_as_next_to_kanji() {
  assert_eq!(line_gaps("値（定義）値\n", true), "値 [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] 値");
  assert_eq!(line_gaps("$x$（定義）$x$\n", true), "𝑥 [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] 𝑥");
  assert_eq!(line_gaps("$x$、$y$\n", true), "𝑥 [0.00] 、 [6.00] 𝑦");
  assert_eq!(line_gaps("$x$「$y$」\n", true), "𝑥 [6.00] 「 [0.00] 𝑦 [0.00] 」");
}

#[test]
fn punctuation_aki_stays_off_without_punctuation_spacing() {
  for source in [
    "$x$（定義）$x$\n",
    "$x$、$y$\n",
    "$x$「$y$」\n",
    "値（定義）abc\n",
  ] {
    let gaps = line_gaps(source, false);

    assert!(all_gaps_zero(&gaps), "どの境界にもアキを入れない: {gaps}");
  }
}

#[test]
fn punctuation_next_to_latin_text_and_other_styles_gets_the_aki() {
  assert_eq!(line_gaps("値（定義）abc\n", true), "値 [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] abc");
  assert_eq!(line_gaps("abc（定義）値\n", true), "abc [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] 値");
  assert_eq!(line_gaps("値\\bold{（定義）}値\n", true), "値 [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] 値");
  assert_eq!(line_gaps("値、\\bold{値}\n", true), "値 [0.00] 、 [6.00] 値");
}

#[test]
fn consecutive_punctuation_across_runs_collapses_like_inside_a_run() {
  let close_open = line_gaps("「値」\\bold{「値」}\n", true);
  let comma_close = line_gaps("値\\bold{値、}」\n", true);

  assert!(close_open.contains("」 [6.00] 「"), "run をまたいでも 」「 は二分 1 つ: {close_open}");
  assert!(comma_close.contains("、 [0.00] 」"), "run をまたいでも 、」 はベタ: {comma_close}");
}

#[test]
fn space_after_punctuation_absorbs_the_aki() {
  assert_eq!(gap_before("値、 abc\n", "abc"), gap_before("値 abc\n", "abc"), "空白の幅だけで二分アキを足さない");
}

#[test]
fn ideographic_space_after_a_question_mark_is_one_em() {
  assert_eq!(gap_before("本当？　次\n", "次"), Length::pt(12.0));
  assert_eq!(gap_before("本当？！　次\n", "次"), Length::pt(12.0));
}

#[test]
fn question_mark_inside_a_sentence_gets_no_aki() {
  assert_eq!(gap_before("本当？と聞く\n", "と"), Length::ZERO);
}

#[test]
fn ideographic_space_absorbs_neighbouring_punctuation_aki() {
  assert_eq!(gap_before("「本当？」　次\n", "次"), Length::pt(12.0), "」の後アキと重ねない");
  assert_eq!(gap_before("本当？　「次」\n", "「"), Length::pt(12.0), "「の前アキと重ねない");
  assert_eq!(gap_before("あ、　い\n", "い"), Length::pt(12.0), "読点の後アキと重ねない");
}

#[test]
fn ideographic_space_across_decoration_boundaries_keeps_one_em() {
  assert_eq!(gap_before("\\bold{本当？}　次\n", "次"), Length::pt(12.0));
  assert_eq!(gap_before("本当？\\bold{　次}\n", "次"), Length::pt(12.0));
}

#[test]
fn ideographic_space_vanishes_at_line_edges() {
  let lines = body_lines(&TestProject::builder().source_text(&format!("{}\n", "あいう？　".repeat(120))).build());
  let full = body_line_edges(&format!("{}\n", "値".repeat(400)))[0].1;

  assert!(lines.len() >= 3, "複数行に折り返すはず");
  for line in &lines[1..] {
    let first = &line_runs(line)[0];
    assert!(!first.run.text.starts_with('　'), "行頭に全角空白を持ち越さない: {:?}", first.run.text);
    assert_eq!(first.dx, Length::ZERO);
  }
  for line in &lines[..lines.len() - 1] {
    let last = last_run(line);
    assert!(!last.run.text.ends_with('　'), "行末に全角空白の字を残さない: {:?}", last.run.text);
    assert!(
      (last.dx + last.width - full).abs() < Length::pt(0.01),
      "行末の字の右端が版面にそろう: {} vs {full}",
      last.dx + last.width
    );
  }
}

#[test]
fn ideographic_space_at_paragraph_and_forced_line_start_vanishes() {
  let paragraph = body_lines(&TestProject::builder().source_text("　あいう\n").build());
  let forced = body_lines(&TestProject::builder().source_text("あいう\\\\　えお\n").build());

  let first = &line_runs(&paragraph[0])[0];
  assert!(first.run.text.starts_with('あ'), "{:?}", first.run.text);
  assert_eq!(first.dx, Length::ZERO);
  let first = &line_runs(&forced[1])[0];
  assert!(first.run.text.starts_with('え'), "{:?}", first.run.text);
  assert_eq!(first.dx, Length::ZERO);
}

#[test]
fn ideographic_space_after_the_first_line_indent_vanishes() {
  for alignment in ["justify", "left"] {
    let project = TestProject::builder()
      .source_text("　あいう\n")
      .style_toml(move |table| {
        test_support::set(table, "text", "first_line_indent", "12pt");
        test_support::set(table, "text", "alignment", alignment);
      })
      .build();

    let first = &line_runs(&body_lines(&project)[0])[0];
    assert!(first.run.text.starts_with('あ'), "{alignment}: {:?}", first.run.text);
    assert_close(first.dx, Length::pt(12.0), alignment);
  }
}

#[test]
fn trailing_ideographic_space_leaves_no_width() {
  assert_eq!(body_line_edges("あいう　\n")[0].1, body_line_edges("あいう\n")[0].1);
  assert_eq!(body_line_edges("あいう　\\\\えお\n")[0].1, body_line_edges("あいう\\\\えお\n")[0].1);
}

/// 本文幅 108pt の版面で `source` を組んだ各行のグリフ列の文字列
fn wrapped_line_texts(source: &str) -> Vec<String> {
  return body_lines(&bracket_project(source, "none", "none").build())
    .iter()
    .map(|line| return line_runs(line).iter().map(|line_run| return line_run.run.text.as_str()).collect())
    .collect();
}

#[test]
fn space_before_a_styled_comma_does_not_send_the_comma_to_the_line_start() {
  for space in [" ", "　"] {
    let across = wrapped_line_texts(&format!("あいうえおかきくけ{space}\\bold{{、}}こ\n"));
    let inside = wrapped_line_texts(&format!("あいうえおかきくけ{space}、こ\n"));

    assert!(across.iter().all(|text| return !text.starts_with('、')), "{space:?}: {across:?}");
    assert_eq!(across, inside, "{space:?}: run の中と同じ分け方");
  }
}

#[test]
fn space_before_a_styled_letter_still_breaks() {
  for space in [" ", "　"] {
    let lines = wrapped_line_texts(&format!("あいうえおかきくけ{space}\\bold{{こ}}さ\n"));

    assert_eq!(lines[1], "こさ", "{space:?}: {lines:?}");
  }
}

#[test]
fn ideographic_space_stays_a_glyph_without_punctuation_spacing() {
  let gaps = line_gaps("本当？　次\n", false);

  assert!(gaps.contains('　'), "{gaps}");
  assert!(all_gaps_zero(&gaps), "{gaps}");
}

#[test]
fn ideographic_space_with_a_combining_mark_stays_a_glyph() {
  let gaps = line_gaps("本当？　\u{3099}次\n", true);

  assert!(gaps.contains("　\u{3099}"), "{gaps}");
}

#[test]
fn index_mark_between_punctuation_and_math_keeps_the_aki() {
  assert_eq!(line_gaps("$x$、\\index{k}$y$\n", true), line_gaps("$x$、$y$\n", true));
}

#[test]
fn footnote_marker_after_punctuation_takes_the_aki() {
  assert_eq!(
    line_gaps("値）\\footnote{a}値\n", true),
    "値 [0.00] ） [0.00] 1 [6.00] 値",
    "番号は ） に付き、アキは番号の後ろ"
  );
  assert_eq!(
    line_gaps("値\\footnote{a}（値\n", true),
    "値 [0.00] 1 [6.00] （ [0.00] 値",
    "番号の後ろの始め括弧にも前アキ"
  );
}

#[test]
fn punctuation_aki_at_a_run_boundary_vanishes_at_line_edges() {
  let lines = body_line_edges(&format!("{}\n", "$x$（$y$）".repeat(120)));
  let full = body_line_edges(&format!("{}\n", "値".repeat(400)))[0].1;

  assert!(lines.len() >= 3, "複数行に折り返すはず");
  for (first_dx, _) in &lines[1..] {
    assert_eq!(*first_dx, Length::ZERO, "行頭に来た境界のアキは残らない");
  }
  for (_, width) in &lines[..lines.len() - 1] {
    assert!(
      (*width - full).abs() < Length::pt(0.01),
      "行末の境界のアキは落ちて右端が版面にそろう: {width} vs {full}"
    );
  }
}

#[test]
fn prose_edge_punctuation_gets_the_aki_next_to_math() {
  let off = line_gaps("$x\\text{（定義）}x$\n", false);

  assert_eq!(line_gaps("$x\\text{（定義）}x$\n", true), "𝑥 [6.00] （ [0.00] 定 [0.00] 義 [0.00] ） [6.00] 𝑥");
  assert!(all_gaps_zero(&off), "アキ調整を切れば入れない: {off}");
}

/// 本文 `source` を組んだ最初のページの各行で、最初のグリフ列のテキスト
fn line_start_texts(source: &str) -> Vec<String> {
  return line_run_layout(source)
    .into_iter()
    .filter_map(|runs| return runs.into_iter().next().map(|(text, ..)| return text))
    .collect();
}

#[test]
fn latin_closing_punctuation_after_a_run_boundary_never_starts_a_line() {
  // 行の切れ目が境界のどこにでも来るよう、前置きの長さを 1 字ずつずらす
  for lead in 80..96 {
    let source = format!("{}{}\n", "値".repeat(lead), "「値」, abc 「値」) abc ".repeat(6));

    for text in &line_start_texts(&source)[1..] {
      assert!(!text.starts_with([',', ')']), "欧文の閉じ約物は行頭に来ない（前置き {lead} 字）: {text:?}");
    }
  }
}

#[test]
fn display_prose_edge_punctuation_gets_the_aki_next_to_math() {
  let (runs, _) = display_parts("\\begin{equation}\nx\\text{（定義）}x\n\\end{equation}\n");
  let gap = |left: usize| return runs[left + 1].dx - (runs[left].dx + runs[left].width);

  let open = runs.iter().position(|line_run| return line_run.run.text == "（").expect("始め括弧があるはず");
  let close = runs.iter().position(|line_run| return line_run.run.text == "）").expect("終わり括弧があるはず");
  assert_eq!(gap(open - 1), Length::pt(6.0), "ディスプレイ数式でも 𝑥（ は二分");
  assert_eq!(gap(close), Length::pt(6.0), "ディスプレイ数式でも ）𝑥 は二分");
}

#[test]
fn ja_latin_aki_across_color_and_bold_matches_plain_text() {
  let plain = line_gaps("日本ABC語\n", true);

  assert_eq!(plain, "日 [0.00] 本 [3.00] ABC [3.00] 語", "1 ノード内は四分 1 つ（12pt の 1/4）");
  assert_eq!(line_gaps("日本\\color[color=#cc0000]{ABC}語\n", true), plain);
  assert_eq!(line_gaps("日本\\bold{ABC}語\n", true), plain);
}

#[test]
fn ja_latin_aki_is_resolved_once_through_nested_and_adjacent_styles() {
  assert_eq!(line_gaps("日本\\color[color=#cc0000]{\\bold{ABC}}語\n", true), "日 [0.00] 本 [3.00] ABC [3.00] 語");
  assert_eq!(
    line_gaps("日本\\bold{AB}\\color[color=#cc0000]{C}語\n", true),
    "日 [0.00] 本 [3.00] AB [0.00] C [3.00] 語"
  );
  assert_eq!(line_gaps("日本\\bold{語}ABC\n", true), "日 [0.00] 本 [0.00] 語 [3.00] ABC");
}

#[test]
fn ja_latin_aki_stays_off_without_punctuation_spacing() {
  for source in [
    "日本ABC語\n",
    "日本\\color[color=#cc0000]{ABC}語\n",
    "日本\\bold{ABC}語\n",
  ] {
    let gaps = line_gaps(source, false);

    assert!(all_gaps_zero(&gaps), "どの境界にもアキを入れない: {gaps}");
  }
}

#[test]
fn ja_latin_aki_skips_code_and_math_boundaries() {
  let code = line_gaps("値\\code{abc}値\n", true);
  let math = line_gaps("値$x$値\n", true);

  assert!(all_gaps_zero(&code), "コードの箱の端には入れない: {code}");
  assert!(all_gaps_zero(&math), "数式の端には入れない: {math}");
}

#[test]
fn ja_latin_aki_respects_spaces_markers_and_line_edges() {
  let forced = body_line_edges("日本\\\\\\bold{ABC}語\n");

  assert_eq!(gap_before("日本 \\bold{ABC}\n", "ABC"), gap_before("日本 ABC\n", "ABC"), "空白の幅だけ");
  assert_eq!(line_gaps("値\\footnote{a}abc\n", true), "値 [0.00] 1 [3.00] abc", "アキは脚注番号の後ろ");
  assert_eq!(line_gaps("値\\href{https://example.com}{abc}\n", true), "値 [3.00] abc");
  assert_eq!(forced[1].0, Length::ZERO, "強制改行の後の行頭にアキは残らない");
}

/// 本文 `source` を組んだ最初のページの各行の、グリフ列の（テキスト, 水平位置, 縦位置, 送り幅）の並び
fn line_run_layout(source: &str) -> Vec<Vec<(String, Length, Length, Length)>> {
  let laid_out = TestProject::builder().source_text(source).build().laid_out();
  return laid_out.pages[0]
    .blocks
    .iter()
    .filter_map(|block| match block {
      PlacedBlock::Line { line, .. } => {
        let mut runs = Vec::new();
        for placed in &line.boxes {
          collect_line_runs(&placed.hbox.content, placed.hbox.width, placed.dx, placed.dy, &mut runs);
        }
        return Some(
          runs
            .into_iter()
            .map(|line_run| return (line_run.run.text, line_run.dx, line_run.dy, line_run.width))
            .collect(),
        );
      },
      _ => return None,
    })
    .collect();
}

#[test]
fn color_only_keeps_positions_and_line_breaks() {
  let plain = line_run_layout(&format!("{}\n", "日本ABC語".repeat(60)));
  let colored = line_run_layout(&format!("{}\n", "日本\\color[color=#cc0000]{ABC}語".repeat(60)));

  assert!(plain.len() >= 3, "複数行に折り返すはず");
  assert_eq!(colored, plain, "色だけを変えても各行のグリフ列の位置と改行位置は変わらない");
}

#[test]
fn prose_edge_punctuation_meets_body_punctuation_like_inside_a_run() {
  assert_eq!(
    line_gaps("値、$\\text{（初期値）}$。\n", true),
    "値 [0.00] 、 [6.00] （ [0.00] 初 [0.00] 期 [0.00] 値 [0.00] ） [0.00] 。",
    "数式の外の約物とは run の内側と同じく 、（ は二分 1 つ・）。 はベタ"
  );
}

#[test]
fn script_levels_use_math_scale_down_and_ssty_glyphs() {
  let runs = first_line_runs("$2^{2^{2}}$\n");

  let twos: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == "2").collect();
  let [base, script, script_script] = twos.as_slice() else {
    panic!("2 が 3 段ぶん並ぶはず: {} 本", twos.len());
  };
  assert!(script.dx >= base.dx + base.width, "上付きは本体の右に置かれる");
  assert!(script.dy > base.dy, "上付きは本体より上に上がる");
  assert!(script_script.dy > base.dy, "さらに内側の上付きも本体より上にある");
  let size = base.run.font_size;
  assert_eq!(script.run.font_size, stix_scaled_size(MathConstant::ScriptPercentScaleDown, size));
  assert_eq!(script_script.run.font_size, stix_scaled_size(MathConstant::ScriptScriptPercentScaleDown, size));
  let glyphs: Vec<u32> = twos.iter().map(|line_run| return line_run.run.glyphs[0].gid).collect();
  assert!(
    glyphs[0] != glyphs[1] && glyphs[1] != glyphs[2] && glyphs[0] != glyphs[2],
    "段ごとに ssty の別の字形のはず: {glyphs:?}"
  );
}

/// 数学用イタリックの 𝑥（U+1D465）
const MATH_X: &str = "\u{1D465}";

/// 数学用イタリックの 𝑖（U+1D456）
const MATH_I: &str = "\u{1D456}";

#[test]
fn superscript_on_a_short_base_sits_at_the_font_shift() {
  let runs = first_line_runs("$x^{2}$\n");

  let base = run_with_text(&runs, MATH_X);
  let sup = run_with_text(&runs, "2");
  // 𝑥 のインクの高さ − SuperscriptBaselineDropMax も、上付きの底の下限も SuperscriptShiftUp に届かない
  // （箱の高さ＝ascender を使うと 762 − 230 で必ず上回るので、この一致はインクで測っていることも確かめる）
  assert_eq!(sup.dy - base.dy, stix_math_length(MathConstant::SuperscriptShiftUp, base.run.font_size));
  assert_eq!(sup.dx, base.dx + base.width, "上付きは基底の右端から始まる");
}

#[test]
fn subscript_on_a_short_base_sits_at_the_font_shift() {
  let runs = first_line_runs("$x_{i}$\n");

  let base = run_with_text(&runs, MATH_X);
  let sub = run_with_text(&runs, MATH_I);
  assert_eq!(base.dy - sub.dy, stix_math_length(MathConstant::SubscriptShiftDown, base.run.font_size));
}

#[test]
fn tall_base_pushes_the_superscript_up() {
  let runs = first_line_runs("$(a)^{2}$\n");

  let paren = run_with_text(&runs, ")");
  let sup = run_with_text(&runs, "2");
  assert!(
    sup.dy - paren.dy > stix_math_length(MathConstant::SuperscriptShiftUp, paren.run.font_size),
    "背の高い基底では 基底の高さ − SuperscriptBaselineDropMax が標準のシフトを上回る: dy={}",
    sup.dy
  );
}

#[test]
fn stacked_scripts_differ_by_the_italic_correction_in_either_order() {
  let placements = |source: &str| {
    let runs = first_line_runs(source);
    let sup = run_with_text(&runs, "2");
    let sub = run_with_text(&runs, MATH_I);
    let base = run_with_text(&runs, MATH_X);
    return (sup.dx, sup.dy, sub.dx, sub.dy, base.run.font_size, base.run.glyphs[0].gid);
  };

  let sub_first = placements("$x_{i}^{2}$\n");
  let sup_first = placements("$x^{2}_{i}$\n");

  assert_eq!(sub_first, sup_first, "書く順序によらず同じ配置");
  let (sup_dx, sup_dy, sub_dx, sub_dy, size, gid) = sub_first;
  assert_eq!(
    sup_dx - sub_dx,
    stix_units(stix_italics_correction(gid), size),
    "上付きは下付きより基底の補正ぶん右（傾いた基底）"
  );
  // STIX Two Math では上付きの底と下付きの頂のギャップが SubSuperscriptGapMin に足りず、両方が離れる
  assert!(sup_dy > stix_math_length(MathConstant::SuperscriptShiftUp, size), "上付きが上がる: {sup_dy}");
  assert!(-sub_dy > stix_math_length(MathConstant::SubscriptShiftDown, size), "下付きが下がる: {sub_dy}");
}

#[test]
fn space_after_script_follows_the_scripts() {
  let runs = first_line_runs("$x^{2}y$\n");

  let base = run_with_text(&runs, MATH_X);
  let sup = run_with_text(&runs, "2");
  let next = run_with_text(&runs, "\u{1D466}");
  assert_eq!(
    next.dx - (sup.dx + sup.width),
    stix_math_length(MathConstant::SpaceAfterScript, base.run.font_size),
    "スクリプトの後ろに SpaceAfterScript が空き、Atom の幅に残る"
  );
}

#[test]
fn script_in_a_non_math_font_is_placed_by_its_ink() {
  let runs = first_line_runs("$x^{あ}$\n");

  let base = run_with_text(&runs, MATH_X);
  let sup = run_with_text(&runs, "あ");
  assert_eq!(
    sup.run.face,
    FontFace::primary(FontType::JapaneseSerif),
    "和文は数式フォントではなく和文フォントで組まれる（テストが別フォントの経路を通っている）"
  );
  assert!(sup.dy - base.dy >= stix_math_length(MathConstant::SuperscriptShiftUp, base.run.font_size));
  assert_eq!(sup.dx, base.dx + base.width);
}

#[test]
fn slanted_glyph_before_an_operator_gets_its_italic_correction() {
  let runs = first_line_runs("$f(x)$\n");

  let (gid, advance) = sole_glyph(run_with_text(&runs, MATH_F));
  assert!(stix_italics_correction(gid) > 0, "𝑓 は補正を持つ（テストの前提）");
  assert_eq!(advance, stix_advance(gid) + stix_italics_correction(gid), "直立の ( の前で 𝑓 の補正が送りに入る");
}

#[test]
fn italic_correction_is_added_only_before_an_upright_glyph() {
  // 𝑥𝑦𝑎 は通常記号の並びで 1 本のグリフ列になる。𝑥 の次の 𝑦 は傾いた字形、𝑦 の次の 𝑎 は補正の登録が無い（直立扱い）
  let runs = first_line_runs("$xya$\n");

  let glyphs = &run_with_text(&runs, &format!("{MATH_X}{MATH_Y}{MATH_A}")).run.glyphs;
  let advances: Vec<i32> = glyphs.iter().map(|glyph| return glyph.x_advance).collect();
  let expected: Vec<i32> = vec![
    stix_advance(glyphs[0].gid),
    stix_advance(glyphs[1].gid) + stix_italics_correction(glyphs[1].gid),
    stix_advance(glyphs[2].gid),
  ];
  assert_eq!(advances, expected, "傾いた字形どうしの間は詰まり、直立の前と末尾だけ補正が入る");
}

#[test]
fn glyph_without_italic_correction_keeps_its_advance() {
  let runs = first_line_runs("$a+1$\n");

  let (gid, advance) = sole_glyph(run_with_text(&runs, MATH_A));
  assert_eq!(stix_italics_correction(gid), 0, "𝑎 は補正の登録が無い（テストの前提）");
  assert_eq!(advance, stix_advance(gid), "登録の無い字形は補正 0");
}

#[test]
fn italic_correction_goes_after_the_combining_mark() {
  let runs = first_line_runs("$x\u{0302}$\n");

  let glyphs = &run_with_text(&runs, &format!("{MATH_X}\u{0302}")).run.glyphs;
  let [base, mark] = glyphs.as_slice() else {
    panic!("𝑥 と結合文字の 2 グリフのはず: {glyphs:?}");
  };
  assert!(stix_italics_correction(base.gid) > 0, "𝑥 は補正を持つ（テストの前提）");
  assert_eq!(base.range, mark.range, "𝑥 と結合文字は同じクラスタ（テストの前提）");
  assert_eq!(base.x_advance, stix_advance(base.gid), "基底の送り幅に補正を入れないので結合文字の位置は動かない");
  assert_eq!(mark.x_advance, stix_italics_correction(base.gid), "補正は結合文字の後ろ（run の末尾）に入る");
}

#[test]
fn italic_correction_goes_after_the_combining_mark_before_an_upright_glyph() {
  let runs = first_line_runs("$x\u{0302}a$\n");

  let glyphs = &run_with_text(&runs, &format!("{MATH_X}\u{0302}{MATH_A}")).run.glyphs;
  let [base, mark, next] = glyphs.as_slice() else {
    panic!("𝑥・結合文字・𝑎 の 3 グリフのはず: {glyphs:?}");
  };
  assert_eq!(stix_italics_correction(next.gid), 0, "𝑎 は補正の登録が無い（テストの前提）");
  let advances = [base.x_advance, mark.x_advance, next.x_advance];
  let expected = [
    stix_advance(base.gid),
    stix_italics_correction(base.gid),
    stix_advance(next.gid),
  ];
  assert_eq!(advances, expected, "補正は結合文字と直立の 𝑎 の間に入る");
}

#[test]
fn combining_mark_does_not_make_the_next_glyph_upright() {
  let runs = first_line_runs("$x\u{0302}y$\n");

  let glyphs = &run_with_text(&runs, &format!("{MATH_X}\u{0302}{MATH_Y}")).run.glyphs;
  let [base, mark, next] = glyphs.as_slice() else {
    panic!("𝑥・結合文字・𝑦 の 3 グリフのはず: {glyphs:?}");
  };
  let advances = [base.x_advance, mark.x_advance, next.x_advance];
  let expected = [
    stix_advance(base.gid),
    0,
    stix_advance(next.gid) + stix_italics_correction(next.gid),
  ];
  assert_eq!(advances, expected, "傾いた 𝑥̂ と 𝑦 の間は詰まり、末尾の 𝑦 だけ補正が入る");
}

/// 本文 `source` の 1 行目で、テキスト `base` のグリフ列の左端から、テキスト `script` のグリフ列の左端までの距離
fn script_offset(source: &str, base: &str, script: &str) -> Length {
  let runs = first_line_runs(source);
  return run_with_text(&runs, script).dx - run_with_text(&runs, base).dx;
}

#[test]
fn combining_mark_keeps_its_place_on_a_scripted_base() {
  let base = format!("{MATH_X}\u{0302}");
  let placements = |source: &str| {
    let runs = first_line_runs(source);
    return run_with_text(&runs, &base)
      .run
      .glyphs
      .iter()
      .map(|glyph| return (glyph.gid, glyph.x_advance, glyph.x_offset, glyph.y_offset))
      .collect::<Vec<_>>();
  };

  let bare = placements("$x\u{0302}$\n");

  for source in ["$x\u{0302}_{2}$\n", "$x\u{0302}^{2}$\n"] {
    assert_eq!(placements(source), bare, "𝑥 と結合文字は 1 本のグリフ列で、配置は `$x̂$` と同じ: {source:?}");
  }
}

#[test]
fn superscript_on_a_base_with_a_combining_mark_sits_as_on_the_bare_char() {
  // 結合文字で基底のインクが高くなり上付きのシフトは変わるが、STIX Two Math の 𝑥 は右上の math kern を持たないので
  // 横位置は高さに依らない
  assert_eq!(
    script_offset("$x\u{0302}^{2}$\n", &format!("{MATH_X}\u{0302}"), "2"),
    script_offset("$x^{2}$\n", MATH_X, "2"),
    "上付きの横位置は結合文字の有無で変わらない"
  );
}

#[test]
fn decomposed_not_equal_sits_as_the_neq_symbol() {
  // `=` と U+0338 は 1 字の関係演算子で、U+0338 は `=` と同じグリフ列に入り（間にアキが無い）、左のアキは `\neq` と同じ
  let offset = |source: &str, sign: &str| {
    let runs = first_line_runs(source);
    return run_with_text(&runs, sign).dx - run_with_text(&runs, MATH_A).dx;
  };

  assert_eq!(
    offset("$a=\u{0338}b$\n", "=\u{0338}"),
    offset("$a\\neq b$\n", "\u{2260}"),
    "分解形の ≠ は \\neq と同じ位置"
  );
}

#[test]
fn direct_symbols_sit_as_their_symbol_commands() {
  // 直接入力した記号は記号コマンドと同じクラスで組むので、記号と前後の字の位置がコマンドと同じ
  let placements = |source: &str| {
    return first_line_runs(source)
      .iter()
      .map(|line_run| return (line_run.run.text.clone(), line_run.dx, line_run.dy))
      .collect::<Vec<_>>();
  };

  for (direct, command) in [
    ("$a≠b$\n", "$a\\neq b$\n"),
    ("$a≤b$\n", "$a\\leq b$\n"),
    ("$a×b$\n", "$a\\times b$\n"),
  ] {
    assert_eq!(placements(direct), placements(command), "{direct:?}");
  }
}

#[test]
fn subscript_on_a_base_with_a_combining_mark_sits_as_on_the_bare_char() {
  let bare = script_offset("$x_{2}$\n", MATH_X, "2");

  // 結合文字 1 つと、2 つ重ねたもの（U+0302 U+0303）
  for marks in ["\u{0302}", "\u{0302}\u{0303}"] {
    let source = format!("$x{marks}_{{2}}$\n");
    assert_eq!(
      script_offset(&source, &format!("{MATH_X}{marks}"), "2"),
      bare,
      "下付きは結合文字を含めた字の補正ぶん引き戻す: {source:?}"
    );
  }
}

#[test]
fn subscript_on_a_base_with_a_combining_mark_takes_the_math_kern_of_the_base_char() {
  // 𝑓 の右下の math kern は下付きを潜り込ませる（`subscript_cuts_in_under_a_base_with_a_bottom_right_kern`）。
  // STIX Two Math の U+0302 の字形は kern の表を持たないので、結合文字の字形で引くと潜り込まない
  assert_eq!(
    script_offset("$f\u{0302}_{n}$\n", &format!("{MATH_F}\u{0302}"), "\u{1D45B}"),
    script_offset("$f_{n}$\n", MATH_F, "\u{1D45B}"),
    "下付きの math kern は結合文字ではなく基底の字の字形の表で引く"
  );
}

#[test]
fn subscript_on_a_calligraphic_letter_sits_as_on_the_script_letter() {
  // `\mathcalligraphic` の字は基底 + VS1（U+FE00）の 1 クラスタ。STIX Two Math は VS1 の字形を持たず、補正 0・kern 表なしの
  // 別の字形で組むので、VS1 の字形で引くと補正も math kern も効かない
  assert_eq!(
    script_offset("$\\mathcalligraphic{F}_{2}$\n", "\u{2131}\u{FE00}", "2"),
    script_offset("$\\mathscript{F}_{2}$\n", "\u{2131}", "2"),
    "下付きは異体字セレクタを含めた字の補正と基底の字の kern で置く"
  );
}

#[test]
fn operator_keeps_its_advance_despite_its_italic_correction() {
  let runs = first_line_runs("$\\int x$\n");

  let (gid, advance) = sole_glyph(run_with_text(&runs, "\u{222B}"));
  assert!(stix_italics_correction(gid) > 0, "∫ は補正を持つ（テストの前提）");
  assert_eq!(advance, stix_advance(gid), "演算子は傾いた字形として扱わず、補正を送りに足さない");
}

#[test]
fn script_content_gets_italic_correction_through_the_atom_path() {
  let runs = first_line_runs("$a^{x}$\n");

  let sup = run_with_text(&runs, MATH_X);
  let (gid, advance) = sole_glyph(sup);
  assert_eq!(advance, stix_advance(gid) + stix_italics_correction(gid), "上付きの中身の 𝑥 も末尾の補正を受ける");
  assert_eq!(sup.width, stix_units(advance, sup.run.font_size), "長さはスクリプト段のフォントサイズで縮む");
}

#[test]
fn subscript_on_a_slanted_base_sits_at_its_advance() {
  let runs = first_line_runs("$x_{2}$\n");

  let base = run_with_text(&runs, MATH_X);
  let sub = run_with_text(&runs, "2");
  let (gid, _) = sole_glyph(base);
  // 補正入りの幅と補正を別々に sp へ丸めるので 1sp までずれうる
  let expected = base.dx + stix_units(stix_advance(gid), base.run.font_size);
  assert!(
    (sub.dx - expected).abs().sp() <= 1,
    "下付きは補正を除いた基底の送り幅の位置: {} vs {expected}",
    sub.dx
  );
}

#[test]
fn large_operator_pulls_its_subscript_back_by_the_italic_correction() {
  let runs = first_line_runs("$\\int_{a}^{n}$\n");

  let base = run_with_text(&runs, "\u{222B}");
  let sup = run_with_text(&runs, "\u{1D45B}");
  let sub = run_with_text(&runs, MATH_A);
  let (gid, _) = sole_glyph(base);
  let correction = stix_units(stix_italics_correction(gid), base.run.font_size);
  assert_eq!(sup.dx, base.dx + base.width, "大型演算子の上付きは基底の右端");
  assert_eq!(sub.dx, base.dx + base.width - correction, "大型演算子の下付きは補正ぶん手前");
}

#[test]
fn scripts_on_an_upright_base_share_a_column() {
  let runs = first_line_runs("$a_{n}^{2}$\n");

  let base = run_with_text(&runs, MATH_A);
  let sup = run_with_text(&runs, "2");
  let sub = run_with_text(&runs, "\u{1D45B}");
  assert_eq!(sup.dx, base.dx + base.width);
  assert_eq!(sub.dx, sup.dx, "補正の登録が無い基底では上下付きが同じ列");
}

#[test]
fn scripts_on_an_empty_base_share_a_column() {
  let runs = first_line_runs("${}_{2}^{3}$\n");

  assert_eq!(run_with_text(&runs, "2").dx, run_with_text(&runs, "3").dx, "空の基底は補正 0");
}

#[test]
fn scripts_on_a_non_math_base_share_a_column() {
  let runs = first_line_runs("$あ_{2}^{3}$\n");

  assert_eq!(
    run_with_text(&runs, "あ").run.face,
    FontFace::primary(FontType::JapaneseSerif),
    "基底は和文フォント（テストの前提）"
  );
  assert_eq!(run_with_text(&runs, "2").dx, run_with_text(&runs, "3").dx, "数式フォント以外の基底は補正 0");
}

#[test]
fn base_ending_with_scripts_takes_no_italic_correction() {
  let runs = first_line_runs("${x^{2}}_{3}^{4}$\n");

  assert_eq!(
    run_with_text(&runs, "3").dx,
    run_with_text(&runs, "4").dx,
    "末尾がスクリプトの基底は、内側の字形の補正を外側の下付きに使わない"
  );
}

#[test]
fn base_ending_with_a_slanted_script_takes_no_italic_correction() {
  // 内側の上付き 𝑓 は補正を持つので、基底の末尾グリフと取り違えると外側の下付きだけが補正ぶん戻る
  let runs = first_line_runs("${x^{f}}_{3}^{4}$\n");

  assert_ne!(
    stix_italics_correction(run_with_text(&runs, MATH_F).run.glyphs[0].gid),
    0,
    "内側の上付きは補正を持つ字形（テストの前提）"
  );
  assert_eq!(
    run_with_text(&runs, "3").dx,
    run_with_text(&runs, "4").dx,
    "末尾がスクリプトの基底は、そのスクリプトの字形の補正を外側の下付きに使わない"
  );
}

#[test]
fn cursor_after_scripts_follows_the_farther_script() {
  let runs = first_line_runs("$\\int_{abc}^{n}y$\n");

  let base = run_with_text(&runs, "\u{222B}");
  let sup = run_with_text(&runs, "\u{1D45B}");
  let sub = run_with_text(&runs, "\u{1D44E}\u{1D44F}\u{1D450}");
  let next = run_with_text(&runs, MATH_Y);
  let sup_end = sup.dx + sup.width;
  let sub_end = sub.dx + sub.width;
  assert!(
    sub_end > sup_end && sub_end > base.dx + base.width,
    "下付きの右端が基底・上付きより遠い（テストの前提）: {sub_end:?} / {sup_end:?}"
  );
  let space = stix_math_length(MathConstant::SpaceAfterScript, base.run.font_size);
  // ∫ は Op、y は Ord なので間に細アキ（3mu = 本文サイズの 3/18）が入る
  let thin_space = (base.run.font_size * 3) / 18.0f64;
  assert_eq!(next.dx, sub_end + space + thin_space, "後続は最も遠いスクリプトの右端 + SpaceAfterScript + 細アキ");
}

/// N-ARY SUMMATION（U+2211）
const SUM: &str = "\u{2211}";

/// N-ARY INTERSECTION（U+22C2）
const BIG_CAP: &str = "\u{22C2}";

/// INTEGRAL（U+222B）
const INTEGRAL: &str = "\u{222B}";

/// 本文 `source` の最初の行で、テキストが `text` のグリフ列（1 グリフ）の gid。
fn inline_gid(source: &str, text: &str) -> u32 { return sole_glyph(run_with_text(&first_line_runs(source), text)).0; }

#[test]
fn display_large_operator_grows_past_the_text_glyph_and_centers_on_the_math_axis() {
  for (command, symbol) in [("sum", SUM), ("bigcap", BIG_CAP), ("int", INTEGRAL)] {
    let (runs, _) = display_parts(&format!("\\begin{{equation}}\n\\{command} x\n\\end{{equation}}\n"));

    let operator = run_with_text(&runs, symbol);
    let (gid, _) = sole_glyph(operator);
    let size = run_with_text(&runs, MATH_X).run.font_size;
    assert_eq!(operator.run.font_size, size, "フォントサイズは変えずに字形を替える: {command}");
    assert_ne!(gid, inline_gid(&format!("$\\{command}$\n"), symbol), "text 段の字形より大きい字形: {command}");
    let (top, bottom) = stix_run_ink(&operator.run);
    let center = operator.dy + (top + bottom) / 2.0;
    let axis = stix_math_length(MathConstant::AxisHeight, size);
    assert!(
      (center - axis).abs() <= Length::from_sp(1),
      "インクの縦中央 {center:?} が数式軸 {axis:?} に載る: {command}"
    );
  }
}

#[test]
fn inline_large_operator_keeps_the_text_glyph_on_the_baseline() {
  let runs = first_line_runs("$\\sum x$\n");

  assert_eq!(
    run_with_text(&runs, SUM).dy,
    Length::ZERO,
    "text 段の大型演算子は軸に合わせず本文のベースラインのまま"
  );
}

#[test]
fn display_integral_pulls_its_subscript_back_by_the_display_glyph_correction() {
  let (runs, _) = display_parts("\\begin{equation}\n\\int_{a}^{n} x\n\\end{equation}\n");

  let base = run_with_text(&runs, INTEGRAL);
  let sup = run_with_text(&runs, "\u{1D45B}");
  let sub = run_with_text(&runs, MATH_A);
  let (gid, _) = sole_glyph(base);
  assert_ne!(gid, inline_gid("$\\int$\n", INTEGRAL), "display 段の字形（テストの前提）");
  let correction = stix_units(stix_italics_correction(gid), base.run.font_size);
  assert!(correction > Length::ZERO, "display 段の ∫ は補正を持つ（テストの前提）");
  assert_eq!(sup.dx, base.dx + base.width, "上付きは基底の右端");
  assert_eq!(sub.dx, base.dx + base.width - correction, "下付きは display の字形の補正ぶん手前");
}

/// 表示数式の大型演算子 `operator` に付く上付き `sup`・下付き `sub` の math kern（フォント単位）を、フォント `font` の表から
/// 組版側と独立に求める
///
/// 補正の高さは、演算子の最後のグリフのインクの頂（底）と、上付きの先頭のグリフのインクの底（下付きの先頭のグリフの頂）。
/// 演算子の最後のグリフの表は、そのグリフのベースラインが式のベースライン（後ろの 𝑥 のベースライン）から `rise` 上に
/// あるものとして引く — グリフ自身のインクの端はそのまま、スクリプトの端は式のベースライン基準の高さから `rise` を引いた
/// 高さで引く。スクリプトのグリフは [`stix_with_math_kerns`] の表に無いので 0。
fn operator_script_kerns(font: &[u8], runs: &[LineRun], symbols: [&str; 3], rise: Length) -> (i32, i32) {
  let operator = run_with_text(runs, symbols[0]);
  let size = operator.run.font_size;
  let gid = last_gid(operator);
  let (top, bottom) = stix_glyph_edges(gid, size);
  let [sup_bottom, sub_top] = operator_script_edges(runs, symbols);
  let kern = |corner: MathKernCorner, heights: [Length; 2]| {
    return heights
      .map(|height| return math_kern_in(font, gid, corner, stix_height_units(height, size)))
      .into_iter()
      .min()
      .expect("高さは 2 つある");
  };
  return (
    kern(MathKernCorner::TopRight, [sup_bottom - rise, top]),
    kern(MathKernCorner::BottomRight, [sub_top - rise, bottom]),
  );
}

/// 表示数式の大型演算子に付く上付きの先頭のグリフのインクの底と、下付きの先頭のグリフのインクの頂（式のベースライン、
/// 後ろの 𝑥 のベースライン基準。`symbols` は演算子・上付き・下付きのテキスト）
fn operator_script_edges(runs: &[LineRun], symbols: [&str; 3]) -> [Length; 2] {
  let [_, sup, sub] = symbols.map(|symbol| return run_with_text(runs, symbol));
  let baseline = run_with_text(runs, MATH_X).dy;
  let first_edges = |line_run: &LineRun| {
    return stix_glyph_edges(line_run.run.glyphs[0].gid, line_run.run.font_size);
  };
  return [
    sup.dy - baseline + first_edges(sup).1,
    sub.dy - baseline + first_edges(sub).0,
  ];
}

/// 表示数式 `source` の大型演算子に付く上付き・下付き（`symbols` は演算子・上付き・下付きのテキスト）が、演算子の最後の
/// グリフ自身のベースラインからの高さで引いた math kern ぶん寄ることを確かめる
///
/// `display_operator_min_height` で演算子の組み方（size variant / glyph assembly）を選ぶ。演算子のグリフ自身のインクの端の
/// 高さはずれに依らないので、演算子の最後のグリフに、上付き（下付き）の先頭のグリフの端を正しいずれと
/// `wrong_rise(箱のずれ)` とで測った 2 つの高さで帯が分かれる表を持たせる。演算子のグリフ自身の端が入る帯の kern を
/// 大きく取り（[`kern_table_splitting`]）、2 つの補正の高さの小さい方を取っても違いが残るようにする。
fn assert_scripts_cut_in_at_the_operator_glyph_heights(
  source: &str,
  symbols: [&str; 3],
  display_operator_min_height: Option<u16>,
  wrong_rise: fn(Length) -> Length,
) {
  let [operator, sup, sub] = symbols;
  let layout = |font: Vec<u8>| {
    return display_parts_of(&TestProject::builder().source_text(source).font_bytes(STIX_MATH_PATH, font).build()).0;
  };
  // kern の表は縦の配置を変えないので、表の無いフォントで演算子の最後のグリフとそのずれを先に測る
  let plain = layout(stix_with_math_kerns(&[], display_operator_min_height));
  let plain_operator = run_with_text(&plain, operator);
  let last = plain_operator.run.glyphs.last().expect("演算子は 1 つ以上のグリフを持つ");
  let size = plain_operator.run.font_size;
  let box_rise = plain_operator.dy - run_with_text(&plain, MATH_X).dy;
  let rise = box_rise + stix_units(last.y_offset, size);
  let wrong = wrong_rise(box_rise);
  assert_ne!(
    rise, wrong,
    "演算子の最後のグリフは誤ったずれと違う高さにある（テストの前提。display 段の字形・glyph assembly になっているか）"
  );
  let (top, bottom) = stix_glyph_edges(last.gid, size);
  let [sup_bottom, sub_top] = operator_script_edges(&plain, symbols);
  let split = |edge: Length, own: Length| {
    let heights = [
      stix_height_units(edge - rise, size),
      stix_height_units(edge - wrong, size),
    ];
    return kern_table_splitting(heights, stix_height_units(own, size));
  };
  let font =
    stix_with_math_kerns(&[(last.gid, split(sup_bottom, top), split(sub_top, bottom))], display_operator_min_height);

  let runs = layout(font.clone());

  let correct = operator_script_kerns(&font, &runs, symbols, rise);
  let mistaken = operator_script_kerns(&font, &runs, symbols, wrong);
  assert_ne!(correct.0, mistaken.0, "誤ったずれで引くと上付きの kern が変わる（テストの前提）");
  assert_ne!(correct.1, mistaken.1, "誤ったずれで引くと下付きの kern が変わる（テストの前提）");
  let base = run_with_text(&runs, operator);
  let end = base.dx + base.width;
  let correction = stix_units(stix_italics_correction(last.gid), size);
  assert_eq!(
    run_with_text(&runs, sup).dx,
    end + stix_units(correct.0, size),
    "上付きは演算子のグリフ自身のベースラインからの高さで引いた kern ぶん寄る"
  );
  assert_eq!(
    run_with_text(&runs, sub).dx,
    end - correction + stix_units(correct.1, size),
    "下付きは補正を除いた位置から、演算子のグリフ自身のベースラインからの高さで引いた kern ぶん寄る"
  );
}

#[test]
fn display_operator_scripts_take_the_math_kern_from_the_operator_baseline() {
  // ⋂ は display 段で size variant になり、インクの縦中央を数式軸に合わせるため縦にずれる。誤りは式のベースラインで引くこと
  assert_scripts_cut_in_at_the_operator_glyph_heights(
    "\\begin{equation}\n{\\bigcap}_{j}^{m} x\n\\end{equation}\n",
    [BIG_CAP, "\u{1D45A}", "\u{1D457}"],
    None,
    |_| return Length::ZERO,
  );
}

#[test]
fn assembled_operator_scripts_take_the_math_kern_from_the_last_part_baseline() {
  // STIX の ∫ の最大の size variant（2347 単位）より高く求めて glyph assembly で組ませる。最後のグリフは最上段の
  // パーツで run の中で縦にずれているので、誤りは箱のずれだけで引くこと
  assert_scripts_cut_in_at_the_operator_glyph_heights(
    "\\begin{equation}\n\\int_{a}^{n} x\n\\end{equation}\n",
    [INTEGRAL, "\u{1D45B}", MATH_A],
    Some(3000),
    |box_rise| return box_rise,
  );
}

#[test]
fn display_sum_stacks_its_limits_centered_above_and_below() {
  let (runs, _) = display_parts("\\begin{equation}\n\\sum_{i}^{n} x\n\\end{equation}\n");

  let operator = run_with_text(&runs, SUM);
  let over = run_with_text(&runs, "\u{1D45B}");
  let under = run_with_text(&runs, MATH_I);
  let size = operator.run.font_size;
  let (gid, _) = sole_glyph(operator);
  assert_eq!(stix_italics_correction(gid), 0, "∑ は補正の登録が無い（テストの前提）");
  let center = |line_run: &LineRun| return line_run.dx + line_run.width / 2.0;
  // 半分の幅を別々に sp へ丸めるので 1sp までずれうる
  assert!(
    (center(over) - center(operator)).abs() <= Length::from_sp(1),
    "補正の無い演算子の上限は演算子の中央"
  );
  assert!(
    (center(under) - center(operator)).abs() <= Length::from_sp(1),
    "補正の無い演算子の下限は演算子の中央"
  );
  let (top, bottom) = stix_run_ink(&operator.run);
  let (_, over_depth) = stix_ink_extent(over);
  let (under_height, _) = stix_ink_extent(under);
  let rise = stix_math_length(MathConstant::UpperLimitBaselineRiseMin, size)
    .max(stix_math_length(MathConstant::UpperLimitGapMin, size) + over_depth);
  let drop = stix_math_length(MathConstant::LowerLimitBaselineDropMin, size)
    .max(stix_math_length(MathConstant::LowerLimitGapMin, size) + under_height);
  assert_eq!(over.dy, operator.dy + top + rise, "上限のベースラインは演算子のインクの頂から上げる");
  assert_eq!(under.dy, operator.dy + bottom - drop, "下限のベースラインは演算子のインクの底から下げる");
}

#[test]
fn wide_lower_limit_widens_the_operator_and_pushes_the_next_atom() {
  let (runs, _) = display_parts("\\begin{equation}\n\\sum_{abc} x\n\\end{equation}\n");

  let operator = run_with_text(&runs, SUM);
  let under = run_with_text(&runs, "\u{1D44E}\u{1D44F}\u{1D450}");
  let next = run_with_text(&runs, MATH_X);
  assert!(under.width > operator.width, "下限が演算子より広い（テストの前提）");
  assert!(operator.dx > under.dx, "演算子は広い下限の中ほどに来る");
  // ∑ は Op、x は Ord なので間に細アキ（3mu）が入る。limits の後ろに SpaceAfterScript は置かない
  let thin_space = (operator.run.font_size * 3) / 18.0f64;
  assert_eq!(next.dx, under.dx + under.width + thin_space, "後続は下限の右端 + 細アキ");
}

#[test]
fn empty_limits_take_no_width_beyond_the_operator() {
  let (runs, _) = display_parts("\\begin{equation}\n\\sum_{}^{} x\n\\end{equation}\n");

  let operator = run_with_text(&runs, SUM);
  let next = run_with_text(&runs, MATH_X);
  let thin_space = (operator.run.font_size * 3) / 18.0f64;
  assert_eq!(next.dx, operator.dx + operator.width + thin_space, "空の範囲は幅を足さない");
}

#[test]
fn inline_sum_keeps_its_limits_at_the_shoulder() {
  let runs = first_line_runs("$\\sum_{i}^{n}$\n");

  let base = run_with_text(&runs, SUM);
  let sup = run_with_text(&runs, "\u{1D45B}");
  let sub = run_with_text(&runs, MATH_I);
  assert_eq!(sup.dx, base.dx + base.width, "インライン数式の上限は肩");
  assert_eq!(sub.dx, sup.dx, "インライン数式の下限は添字（補正 0 なので上付きと同じ列）");
}

/// 数学用イタリックの 𝑛（U+1D45B）
const MATH_N: &str = "\u{1D45B}";

/// グリフ列の末尾のグリフ ID
fn last_gid(line_run: &LineRun) -> u32 {
  return line_run.run.glyphs.last().expect("グリフ列は 1 つ以上のグリフを持つはず").gid;
}

#[test]
fn display_lim_stacks_its_limit_centered_below_without_growing() {
  let (runs, _) = display_parts("\\begin{equation}\n\\lim_{n} x\n\\end{equation}\n");

  let operator = run_with_text(&runs, "lim");
  let under = run_with_text(&runs, MATH_N);
  let next = run_with_text(&runs, MATH_X);
  let size = operator.run.font_size;
  assert_eq!(stix_italics_correction(last_gid(operator)), 0, "立体の m は補正の登録が無い（テストの前提）");
  assert_eq!(size, next.run.font_size, "演算子名は display 段でも拡大しない");
  assert_eq!(operator.dy, next.dy, "演算子名は数式軸へ寄せずベースラインのまま");
  let center = |line_run: &LineRun| return line_run.dx + line_run.width / 2.0;
  // 半分の幅を別々に sp へ丸めるので 1sp までずれうる
  assert!((center(under) - center(operator)).abs() <= Length::from_sp(1), "下限は lim の中央");
  let (_, bottom) = stix_run_ink(&operator.run);
  let (under_height, _) = stix_ink_extent(under);
  let drop = stix_math_length(MathConstant::LowerLimitBaselineDropMin, size)
    .max(stix_math_length(MathConstant::LowerLimitGapMin, size) + under_height);
  assert_eq!(under.dy, operator.dy + bottom - drop, "下限は大型演算子と同じ定数で演算子のインクの底から下げる");
}

#[test]
fn inline_lim_keeps_its_limit_at_the_subscript() {
  let runs = first_line_runs("$\\lim_{i}$\n");

  let base = run_with_text(&runs, "lim");
  let sub = run_with_text(&runs, MATH_I);
  assert_eq!(stix_italics_correction(last_gid(base)), 0, "立体の m は補正の登録が無い（テストの前提）");
  assert_ne!(
    stix_math_kern(last_gid(base), MathKernCorner::BottomRight, 0),
    0,
    "STIX の立体の m は右下の math kern を持つ（テストの前提）"
  );
  assert_eq!(sub.dx, base.dx + base.width, "演算子名は 1 字ではないので、末尾の字の math kern で寄せない");
  assert!(sub.dy < base.dy, "添字はベースラインより下");
}

/// 立体の g に持たせる補正（フォント単位）
const UPRIGHT_G_CORRECTION: i16 = 150;

/// 立体の g に持たせる、高さによらない右上・右下の math kern（フォント単位。表の書式は [`stix_with_math_kerns`]）
const UPRIGHT_G_KERN: [i16; 3] = [0, -80, -80];

/// インライン数式 `source` を、立体の g に [`UPRIGHT_G_CORRECTION`] の補正と右上・右下の [`UPRIGHT_G_KERN`] だけを持たせた
/// STIX で組み、最初の行のグリフ列と立体の g のグリフ ID を返す
fn runs_with_upright_g_correction_and_kerns(source: &str) -> (Vec<LineRun>, u32) {
  let gid = last_gid(run_with_text(&first_line_runs("$\\log x$\n"), "log"));
  let font = stix_with_corrections_and_kerns(&[(gid, UPRIGHT_G_CORRECTION)], &[(gid, UPRIGHT_G_KERN, UPRIGHT_G_KERN)]);
  return (first_line_runs_with_math_font(source, font), gid);
}

#[test]
fn operator_name_places_its_scripts_at_its_end_without_the_last_letter_kern() {
  let (runs, gid) = runs_with_upright_g_correction_and_kerns("$\\log_{n}^{2}$\n");

  let base = run_with_text(&runs, "log");
  let sup = run_with_text(&runs, "2");
  let sub = run_with_text(&runs, MATH_N);
  let last = base.run.glyphs.last().expect("演算子名は 1 つ以上のグリフを持つ");
  assert_eq!(last.gid, gid, "log の最後の字は書き換えた立体の g（テストの前提）");
  assert_eq!(
    last.x_advance,
    stix_advance(gid) + i32::from(UPRIGHT_G_CORRECTION),
    "最後の字の補正は語の送り幅に入る"
  );
  assert_eq!(sup.dx, base.dx + base.width, "上付きは語の右端で、末尾の字の math kern で寄せない");
  assert_eq!(sub.dx, base.dx + base.width, "下付きも語の右端で、補正で引き戻さず math kern でも寄せない");
}

#[test]
fn single_upright_letter_base_takes_its_correction_and_kerns() {
  // 演算子名のテストと同じフォント・同じ字形で、1 字の基底なら補正と math kern が効く（フォントの書き換えが効いている対照）
  let (runs, gid) = runs_with_upright_g_correction_and_kerns("$\\mathserif{g}_{n}^{2}$\n");

  let base = run_with_text(&runs, "g");
  let sup = run_with_text(&runs, "2");
  let sub = run_with_text(&runs, MATH_N);
  assert_eq!(sole_glyph(base).0, gid, "\\mathserif{{g}} は演算子名の g と同じ字形（テストの前提）");
  let size = base.run.font_size;
  let kern = stix_units(i32::from(UPRIGHT_G_KERN[1]), size);
  let correction = stix_units(i32::from(UPRIGHT_G_CORRECTION), size);
  assert_eq!(sup.dx, base.dx + base.width + kern, "上付きは基底の右端から math kern ぶん寄せる");
  // 補正入りの幅と補正を別々に sp へ丸めるので 1sp までずれうる
  let expected = base.dx + base.width - correction + kern;
  assert!(
    (sub.dx - expected).abs().sp() <= 1,
    "下付きは補正ぶん戻して math kern ぶん寄せる: {} vs {expected}",
    sub.dx
  );
}

#[test]
fn sin_is_upright_and_takes_a_thin_space_before_its_argument() {
  let runs = first_line_runs("$\\sin x$\n");

  let operator = run_with_text(&runs, "sin");
  let argument = run_with_text(&runs, MATH_X);
  let thin_space = (operator.run.font_size * 3) / 18.0f64;
  assert_eq!(argument.dx, operator.dx + operator.width + thin_space, "sin と x の間に細アキ");
}

#[test]
fn display_sin_keeps_its_scripts_at_the_shoulder() {
  let (runs, _) = display_parts("\\begin{equation}\n\\sin^{2} x\n\\end{equation}\n");

  let base = run_with_text(&runs, "sin");
  let sup = run_with_text(&runs, "2");
  assert_eq!(stix_italics_correction(last_gid(base)), 0, "立体の n は補正の登録が無い（テストの前提）");
  assert_eq!(sup.dx, base.dx + base.width, "範囲を取らない演算子名は表示数式でも肩");
  assert!(sup.dy > base.dy, "肩はベースラインより上");
}

#[test]
fn display_limsup_centers_its_limit_under_both_words() {
  let (runs, _) = display_parts("\\begin{equation}\n\\limsup_{n} x\n\\end{equation}\n");

  let lim = run_with_text(&runs, "lim");
  let sup = run_with_text(&runs, "sup");
  let under = run_with_text(&runs, MATH_N);
  let thin_space = (lim.run.font_size * 3) / 18.0f64;
  assert_eq!(sup.dx, lim.dx + lim.width + thin_space, "lim と sup の間に細アキ");
  assert_eq!(stix_italics_correction(last_gid(sup)), 0, "立体の p は補正の登録が無い（テストの前提）");
  let operator_center = (lim.dx + sup.dx + sup.width) / 2.0f64;
  assert!(
    (under.dx + under.width / 2.0 - operator_center).abs() <= Length::from_sp(1),
    "下限は lim sup 全体の中央"
  );
}

/// 演算子名の最後の字に持たせるイタリック補正（フォント単位。STIX の立体の英字は補正を持たないので書き換えて足す）
const LAST_LETTER_CORRECTION: i16 = 150;

/// 表示数式 `source` を、演算子名 `word` の最後のグリフに [`LAST_LETTER_CORRECTION`] の補正を持たせ math kern を除いた
/// STIX で組み、本体のグリフ列とそのグリフ ID を返す
fn display_runs_with_last_letter_correction(source: &str, word: &str) -> (Vec<LineRun>, u32) {
  let layout = |font: Vec<u8>| {
    return display_parts_of(&TestProject::builder().source_text(source).font_bytes(STIX_MATH_PATH, font).build()).0;
  };
  let plain = layout(stix_with_math_kerns(&[], None));
  let gid = last_gid(run_with_text(&plain, word));
  return (layout(stix_with_italics_corrections(&[(gid, LAST_LETTER_CORRECTION)])), gid);
}

#[test]
fn operator_name_keeps_the_correction_of_its_last_letter_inside_its_width() {
  let (runs, gid) =
    display_runs_with_last_letter_correction("\\begin{equation}\n\\log_{n}^{2} x\n\\end{equation}\n", "log");

  let base = run_with_text(&runs, "log");
  let sup = run_with_text(&runs, "2");
  let sub = run_with_text(&runs, MATH_N);
  let last = base.run.glyphs.last().expect("演算子名は 1 つ以上のグリフを持つ");
  assert_eq!(
    last.x_advance,
    stix_advance(gid) + i32::from(LAST_LETTER_CORRECTION),
    "最後の字の補正は語の送り幅に入る"
  );
  assert_eq!(sup.dx, base.dx + base.width, "上付きは補正の後ろ");
  assert_eq!(sub.dx, base.dx + base.width, "演算子名は 1 字ではないので、下付きを補正ぶん引き戻さない");
}

#[test]
fn display_operator_name_centers_its_limits_without_shifting_by_the_correction() {
  let (runs, _) =
    display_runs_with_last_letter_correction("\\begin{equation}\n\\inf_{n}^{m} x\n\\end{equation}\n", "inf");

  let operator = run_with_text(&runs, "inf");
  let over = run_with_text(&runs, "\u{1D45A}");
  let under = run_with_text(&runs, MATH_N);
  let center = |line_run: &LineRun| return line_run.dx + line_run.width / 2.0;
  assert!(
    (center(over) - center(operator)).abs() <= Length::from_sp(1),
    "上限は補正込みの語の中央（補正の半分だけ右へずらさない）"
  );
  assert!(
    (center(under) - center(operator)).abs() <= Length::from_sp(1),
    "下限は補正込みの語の中央（補正の半分だけ左へずらさない）"
  );
}

#[test]
fn inline_fraction_stacks_script_size_parts_around_a_rule_on_the_math_axis() {
  let (runs, rules) = first_line_parts("$y\\frac{a}{b}$\n");

  let reference = run_with_text(&runs, MATH_Y);
  let numerator = run_with_text(&runs, MATH_A);
  let denominator = run_with_text(&runs, MATH_B);
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let size = reference.run.font_size;
  let thickness = stix_math_length(MathConstant::FractionRuleThickness, size);
  assert_eq!(
    numerator.run.font_size,
    stix_scaled_size(MathConstant::ScriptPercentScaleDown, size),
    "text 段の分子は script 段"
  );
  assert_eq!(denominator.run.font_size, numerator.run.font_size);
  assert_eq!(rule.top - rule.bottom, thickness);
  assert_eq!(
    rule.bottom - reference.dy,
    stix_math_length(MathConstant::AxisHeight, size) - thickness / 2.0,
    "罫の中心は数式軸"
  );
  let (_, numerator_depth) = stix_ink_extent(numerator);
  let (denominator_height, _) = stix_ink_extent(denominator);
  assert_eq!(numerator.dy - reference.dy, expected_numerator_shift(size, false, numerator_depth));
  assert_eq!(reference.dy - denominator.dy, expected_denominator_shift(size, false, denominator_height));
  assert_eq!(rule.width, numerator.width.max(denominator.width), "罫は分子・分母の幅の最大");
  assert_eq!(numerator.dx - rule.dx, ((rule.width - numerator.width) / 2.0f32).max(Length::ZERO), "分子は中央");
  assert_eq!(
    denominator.dx - rule.dx,
    ((rule.width - denominator.width) / 2.0f32).max(Length::ZERO),
    "分母は中央"
  );
  assert_eq!(rule.dx - (reference.dx + reference.width), FRACTION_PADDING, "罫の前に左のアキ");
}

#[test]
fn display_fraction_uses_display_style_constants_and_text_size_parts() {
  let (runs, rules) = display_parts("\\begin{equation}\nx\\frac{y}{d}\n\\end{equation}\n");

  let reference = run_with_text(&runs, MATH_X);
  let numerator = run_with_text(&runs, MATH_Y);
  let denominator = run_with_text(&runs, MATH_D);
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let size = reference.run.font_size;
  assert_eq!(numerator.run.font_size, size, "display 段の分子は text 段で縮めない");
  let (_, numerator_depth) = stix_ink_extent(numerator);
  let gap_rule = stix_math_length(MathConstant::AxisHeight, size)
    + stix_math_length(MathConstant::FractionRuleThickness, size) / 2.0
    + stix_math_length(MathConstant::FractionNumDisplayStyleGapMin, size)
    + numerator_depth;
  assert!(
    gap_rule > stix_math_length(MathConstant::FractionNumeratorDisplayStyleShiftUp, size),
    "𝑦 の深いインクでは display のギャップの下限が標準のシフトを上回る（入力の前提）"
  );
  assert_eq!(numerator.dy - reference.dy, gap_rule);
  let (denominator_height, _) = stix_ink_extent(denominator);
  assert_eq!(reference.dy - denominator.dy, expected_denominator_shift(size, true, denominator_height));
  assert_eq!(rule.top - rule.bottom, stix_math_length(MathConstant::FractionRuleThickness, size));
}

#[test]
fn fraction_in_a_display_superscript_uses_text_constants_at_script_size() {
  let (runs, rules) = display_parts("\\begin{equation}\nx^{\\frac{a}{b}}\n\\end{equation}\n");

  let reference = run_with_text(&runs, MATH_X);
  let numerator = run_with_text(&runs, MATH_A);
  let denominator = run_with_text(&runs, MATH_B);
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let size = reference.run.font_size;
  let script = stix_scaled_size(MathConstant::ScriptPercentScaleDown, size);
  assert_eq!(numerator.run.font_size, stix_scaled_size(MathConstant::ScriptScriptPercentScaleDown, size));
  assert_eq!(
    rule.top - rule.bottom,
    stix_math_length(MathConstant::FractionRuleThickness, script),
    "罫の太さは分数の段（script）の大きさ"
  );
  let (_, numerator_depth) = stix_ink_extent(numerator);
  let (denominator_height, _) = stix_ink_extent(denominator);
  assert_eq!(
    numerator.dy - denominator.dy,
    expected_numerator_shift(script, false, numerator_depth)
      + expected_denominator_shift(script, false, denominator_height),
    "上付きの中の分数は display の定数を使わない"
  );
}

#[test]
fn nested_fraction_draws_a_thinner_inner_rule() {
  let (runs, rules) = first_line_parts("$y\\frac{\\frac{a}{b}}{c}$\n");

  let size = run_with_text(&runs, MATH_Y).run.font_size;
  // 収集は出現順で、外側の分数の子は 分子（内側の分数）→ 分母 → 罫 の順
  let [inner, outer] = rules.as_slice() else {
    panic!("罫は 2 本のはず: {} 本", rules.len());
  };
  let script = stix_scaled_size(MathConstant::ScriptPercentScaleDown, size);
  assert_eq!(inner.top - inner.bottom, stix_math_length(MathConstant::FractionRuleThickness, script));
  assert_eq!(outer.top - outer.bottom, stix_math_length(MathConstant::FractionRuleThickness, size));
  let denominator = run_with_text(&runs, "\u{1D450}");
  assert_eq!(
    outer.width,
    (inner.width + FRACTION_PADDING + FRACTION_PADDING).max(denominator.width),
    "外側の罫は 内側の分数（両側のアキ込み）と分母 𝑐 の幅の最大"
  );
}

#[test]
fn adjacent_fraction_rules_do_not_touch() {
  let (_, rules) = first_line_parts("$\\frac{a}{b}\\frac{c}{d}$\n");

  let [first, second] = rules.as_slice() else {
    panic!("罫は 2 本のはず: {} 本", rules.len());
  };
  assert_eq!(
    second.dx - (first.dx + first.width),
    FRACTION_PADDING + FRACTION_PADDING,
    "左右のアキの和だけ離れる"
  );
}

#[test]
fn superscript_in_a_denominator_uses_the_cramped_shift() {
  let runs = first_line_runs("$\\frac{x^{2}}{x^{2}}$\n");

  let bases: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == MATH_X).collect();
  let sups: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == "2").collect();
  let ([numerator, denominator], [numerator_sup, denominator_sup]) = (bases.as_slice(), sups.as_slice()) else {
    panic!("𝑥 と 2 が分子・分母に 1 つずつのはず");
  };
  let size = numerator.run.font_size;
  // script 段の 𝑥 は ssty 字形（インク −10..517）。517 − SuperscriptBaselineDropMax 230 = 287 は cramped のシフト 252 と
  // 標準のシフト 360 の間なので、cramped かどうかで結果が分かれる
  let (base_height, _) = stix_ink_extent(numerator);
  let (_, sup_depth) = stix_ink_extent(numerator_sup);
  let normal = expected_superscript_shift(size, false, base_height, sup_depth);
  let cramped = expected_superscript_shift(size, true, base_height, sup_depth);
  assert_ne!(normal, cramped, "入力の前提: cramped かどうかでシフトが変わる");
  assert_eq!(numerator_sup.dy - numerator.dy, normal, "分子は cramped でない");
  assert_eq!(denominator_sup.dy - denominator.dy, cramped, "分母は cramped");
}

#[test]
fn fraction_rule_is_painted_as_a_filled_rect() {
  let compilation = TestProject::builder()
    .source_text("$y\\frac{a}{b}$\n")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("分数の compile は成功するはず: {:?}", failure.into_report()));

  let ops: Vec<&PaintOp> = compilation.publication.pages().iter().flat_map(|page| return page.ops()).collect();
  let size = ops
    .iter()
    .find_map(|op| match op {
      PaintOp::DrawGlyphRun { run, .. } if run.text == MATH_Y => return Some(run.font_size),
      _ => return None,
    })
    .expect("𝑦 のグリフ列があるはず");
  let heights: Vec<f32> = ops
    .iter()
    .filter_map(|op| match op {
      PaintOp::FillRect { rect, color: None } => return Some(rect.height()),
      _ => return None,
    })
    .collect();
  assert!(
    heights.contains(&stix_math_length(MathConstant::FractionRuleThickness, size).to_pt()),
    "罫は太さ FractionRuleThickness の黒の塗りつぶし矩形になる: {heights:?}"
  );
}

#[test]
fn colored_inline_math_paints_glyphs_and_rules_in_the_color() {
  let red = Color::new(0xcc, 0x00, 0x00);
  let source = "\\color[color=#cc0000]{$x^{2}+\\frac{a}{b}+\\sqrt{c}+\\paren{\\frac{d}{e}}+y^{\\paren{z}}+\\hat{f}+\
                \\widehat{g}+\\widehat{ghk}+\\overline{i}+\\sum j+\\binom{m}{n}$}\n";

  let compilation = TestProject::builder()
    .source_text(source)
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("色付き数式の compile は成功するはず: {:?}", failure.into_report()));

  let ops: Vec<&PaintOp> = compilation.publication.pages().iter().flat_map(|page| return page.ops()).collect();
  let glyph_colors: Vec<Option<Color>> = ops
    .iter()
    .filter_map(|op| match op {
      PaintOp::DrawGlyphRun { run, .. } if run.face == FontFace::MATH => return Some(run.color),
      _ => return None,
    })
    .collect();
  let rule_colors: Vec<Option<[u8; 3]>> = ops
    .iter()
    .filter_map(|op| match op {
      PaintOp::FillRect { color, .. } => return Some(*color),
      _ => return None,
    })
    .collect();
  assert!(
    !glyph_colors.is_empty() && glyph_colors.iter().all(|color| return *color == Some(red)),
    "数式の字・伸縮括弧（伸ばす / 伸ばさない）・二項係数の括弧と上下・根号記号・アクセント記号（固定 / 広幅）・演算子は指定色: {glyph_colors:?}"
  );
  assert_eq!(
    rule_colors,
    vec![Some(red.rgb()); 4],
    "分数線 2 本・根号の横線・上線は指定色の矩形（二項係数は罫を足さない）"
  );
}

#[test]
fn empty_fraction_compiles_with_a_zero_width_rule() {
  let (_, rules) = first_line_parts("$\\frac{}{}$\n");

  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  assert_eq!(rule.width, Length::ZERO);
  TestProject::builder()
    .source_text("$\\frac{}{}$\n")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("空の分数も描画矩形を作れて compile は成功するはず: {:?}", failure.into_report()));
}

/// 数式イタリックの k（U+1D458）
const MATH_K: &str = "\u{1D458}";

/// 積みの段のフォントサイズ `size` で、インクの深さ `top_depth` の上段を上げる量と、インクの高さ `bottom_height` の下段を
/// 下げる量（MathML Core §3.3.2.2。不足するギャップは上下に半分ずつ足す）。
fn expected_stack_shifts(size: Length, display: bool, top_depth: Length, bottom_height: Length) -> (Length, Length) {
  let (up, down, gap_min) = if display {
    (
      MathConstant::StackTopDisplayStyleShiftUp,
      MathConstant::StackBottomDisplayStyleShiftDown,
      MathConstant::StackDisplayStyleGapMin,
    )
  } else {
    (MathConstant::StackTopShiftUp, MathConstant::StackBottomShiftDown, MathConstant::StackGapMin)
  };
  let (up, down) = (stix_math_length(up, size), stix_math_length(down, size));
  let delta = stix_math_length(gap_min, size) - ((down - bottom_height) + (up - top_depth));
  if delta <= Length::ZERO {
    return (up, down);
  }
  let half = delta / 2.0;
  return (up + half, down + (delta - half));
}

#[test]
fn inline_binomial_stacks_script_size_parts_without_a_rule() {
  let (runs, rules) = first_line_parts("$y\\binom{n}{k}$\n");

  assert!(rules.is_empty(), "二項係数は罫を引かない");
  let reference = run_with_text(&runs, MATH_Y);
  let top = run_with_text(&runs, MATH_N);
  let bottom = run_with_text(&runs, MATH_K);
  let size = reference.run.font_size;
  assert_eq!(
    top.run.font_size,
    stix_scaled_size(MathConstant::ScriptPercentScaleDown, size),
    "text 段の上段は script 段"
  );
  assert_eq!(bottom.run.font_size, top.run.font_size);
  let (up, down) = expected_stack_shifts(size, false, stix_ink_extent(top).1, stix_ink_extent(bottom).0);
  assert_eq!(top.dy - reference.dy, up);
  assert_eq!(reference.dy - bottom.dy, down);
}

#[test]
fn display_binomial_uses_display_stack_constants_and_text_size_parts() {
  let (runs, rules) = display_parts("\\begin{equation}\nx\\binom{n}{k}\n\\end{equation}\n");

  assert!(rules.is_empty());
  let reference = run_with_text(&runs, MATH_X);
  let top = run_with_text(&runs, MATH_N);
  let bottom = run_with_text(&runs, MATH_K);
  let size = reference.run.font_size;
  assert_eq!(top.run.font_size, size, "display 段の上段は text 段で縮めない");
  let (up, down) = expected_stack_shifts(size, true, stix_ink_extent(top).1, stix_ink_extent(bottom).0);
  assert_eq!(top.dy - reference.dy, up);
  assert_eq!(reference.dy - bottom.dy, down);
}

#[test]
fn binomial_parens_cover_the_stack_and_center_on_the_math_axis() {
  let runs = first_line_runs("$\\binom{n}{k}$\n");

  let top = run_with_text(&runs, MATH_N);
  let bottom = run_with_text(&runs, MATH_K);
  let stack_top = top.dy + stix_ink_extent(top).0;
  let stack_bottom = bottom.dy - stix_ink_extent(bottom).1;
  let (left, right) = fence_pair(&runs, "(", ")");
  for delimiter in [left, right] {
    let size = delimiter.run.font_size;
    assert_eq!(size, inline_math_size(), "括弧はフォントサイズを変えずに伸ばす");
    let (ink_top, ink_bottom) = stix_run_ink(&delimiter.run);
    let axis = stix_math_length(MathConstant::AxisHeight, size);
    let center = delimiter.dy + (ink_top + ink_bottom) / 2.0;
    assert!(
      (center - axis).abs() <= Length::from_sp(1),
      "括弧のインクの縦中央 {center:?} が数式軸 {axis:?} に載るはず"
    );
    // size variant は advanceMeasurement で選ぶので、インクはそれより 0.01em 未満だけ短いことがある
    let slack = size * 0.01;
    assert!(delimiter.dy + ink_top + slack >= stack_top, "括弧は上段のインクの頂まで届くはず");
    assert!(delimiter.dy + ink_bottom - slack <= stack_bottom, "括弧は下段のインクの底まで届くはず");
  }
}

#[test]
fn long_top_part_centers_the_bottom_part() {
  let runs = first_line_runs("$\\binom{nnn}{k}$\n");

  let top = run_with_text(&runs, &MATH_N.repeat(3));
  let bottom = run_with_text(&runs, MATH_K);
  let (left, _) = fence_pair(&runs, "(", ")");
  assert_eq!(top.dx, left.dx + left.width + FRACTION_PADDING, "広い上段は左括弧の直後にアキを空けて始まる");
  let top_center = top.dx + top.width / 2.0;
  let bottom_center = bottom.dx + bottom.width / 2.0;
  assert!(
    (top_center - bottom_center).abs() <= Length::from_sp(1),
    "下段は上段の幅の中央に置く: {top_center:?} / {bottom_center:?}"
  );
}

#[test]
fn binomial_takes_the_spacing_of_a_fence() {
  let binomial = first_line_runs("$a+\\binom{n}{k}$\n");
  let fenced = first_line_runs("$a+\\paren{n}$\n");

  let gap = |runs: &[LineRun]| {
    let plus = run_with_text(runs, "+");
    let (left, _) = fence_pair(runs, "(", ")");
    return left.dx - (plus.dx + plus.width);
  };
  assert_eq!(gap(&binomial), gap(&fenced), "二項係数は伸縮括弧と同じく左端 Open として隣とアキを取る");
}

#[test]
fn binomial_in_a_superscript_is_set_at_the_script_size() {
  let runs = first_line_runs("$x^{\\binom{n}{k}}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  let size = inline_math_size();
  let script = stix_scaled_size(MathConstant::ScriptPercentScaleDown, size);
  assert_eq!(left.run.font_size, script, "上付きの中の括弧は上付きの段の大きさ");
  assert_eq!(right.run.font_size, script, "上付きの中の括弧は上付きの段の大きさ");
  assert_eq!(
    run_with_text(&runs, MATH_N).run.font_size,
    stix_scaled_size(MathConstant::ScriptScriptPercentScaleDown, size),
    "script 段の上段は scriptscript 段"
  );
}

#[test]
fn superscript_on_a_binomial_starts_after_the_close_paren() {
  let runs = first_line_runs("$\\binom{n}{k}^{2}$\n");

  let (_, right) = fence_pair(&runs, "(", ")");
  let two = run_with_text(&runs, "2");
  assert!(two.dx >= right.dx + right.width, "上付きは右の括弧の後ろから始まる");
  assert_eq!(two.run.font_size, stix_scaled_size(MathConstant::ScriptPercentScaleDown, inline_math_size()));
}

#[test]
fn nested_binomial_parts_keep_the_gap_and_the_outer_parens_cover_them() {
  let (runs, rules) = display_parts("\\begin{equation}\n\\binom{\\frac{a}{b}}{\\binom{n}{k}}\n\\end{equation}\n");

  let [rule] = rules.as_slice() else {
    panic!("罫は上段の分数の 1 本だけのはず: {} 本", rules.len());
  };
  let opens: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == "(").collect();
  let [outer, inner] = opens.as_slice() else {
    panic!("左の括弧は外側と内側の 2 つのはず: {} 個", opens.len());
  };
  let inner_close = runs.iter().rev().nth(1).expect("内側の右括弧があるはず");
  assert_eq!(inner_close.run.text, ")", "末尾から 2 番目は内側の右括弧のはず");
  let numerator = run_with_text(&runs, MATH_A);
  let denominator = run_with_text(&runs, MATH_B);
  let size = outer.run.font_size;
  let top_part_bottom = (denominator.dy - stix_ink_extent(denominator).1).min(rule.bottom);
  let bottom_part_top = [*inner, inner_close]
    .into_iter()
    .map(|delimiter| return delimiter.dy + stix_run_ink(&delimiter.run).0)
    .chain([MATH_N, MATH_K].map(|text| {
      let part = run_with_text(&runs, text);
      return part.dy + stix_ink_extent(part).0;
    }))
    .fold(Length::ZERO, Length::max);
  assert!(
    top_part_bottom - bottom_part_top + Length::from_sp(1)
      >= stix_math_length(MathConstant::StackDisplayStyleGapMin, size),
    "上段と下段のインクの間は display のギャップの下限以上"
  );
  let (outer_top, outer_bottom) = stix_run_ink(&outer.run);
  let slack = size * 0.01;
  assert!(
    outer.dy + outer_top + slack >= numerator.dy + stix_ink_extent(numerator).0,
    "外側の括弧は上段の分子の頂まで届く"
  );
  assert!(
    outer.dy + outer_bottom - slack <= inner.dy + stix_run_ink(&inner.run).1,
    "外側の括弧は内側の括弧の底まで届く"
  );
}

#[test]
fn empty_binomial_compiles_with_the_parens_around_the_padding() {
  let (runs, rules) = first_line_parts("$\\binom{}{}$\n");

  assert!(rules.is_empty(), "空の二項係数も罫を引かない");
  let (left, right) = fence_pair(&runs, "(", ")");
  assert_eq!(right.dx, left.dx + left.width + FRACTION_PADDING + FRACTION_PADDING, "空の積みの幅は左右のアキだけ");
}

/// 本文領域の高さが 100pt（用紙 200pt・上下余白 50pt）の版面で本文 `source` を組んだ全ページの行のグリフの数
/// （glyph assembly のパーツも 1 つと数える）。`toc` が真なら目次も組む
fn short_page_glyph_count(source: &str, toc: bool) -> usize {
  let laid_out = TestProject::builder()
    .source_text(source)
    .config_toml(|table| test_support::set(table, "pdf", "height", "200pt"))
    .style_toml(move |table| {
      test_support::set(table, "page", "margin_top", "50pt");
      test_support::set(table, "page", "margin_bottom", "50pt");
      test_support::set(table, "toc", "enabled", toc);
    })
    .build()
    .laid_out();
  let mut runs = Vec::new();
  for block in laid_out.pages.iter().flat_map(|page| return page.blocks.iter()) {
    if let PlacedBlock::Line { line, .. } = block {
      for placed in &line.boxes {
        collect_line_runs(&placed.hbox.content, placed.hbox.width, placed.dx, placed.dy, &mut runs);
      }
    }
  }
  return runs.iter().map(|line_run| return line_run.run.glyphs.len()).sum();
}

/// 等間隔の 3 つの深さ `depths` で組んだグリフの数 `count` の増分が、後で前の 2 倍を超えない（深さに対して指数的に
/// 伸びない）ことを確かめる
fn assert_grows_linearly(label: &str, depths: [usize; 3], count: impl Fn(usize) -> usize) {
  let [first, second, third] = depths.map(count);

  assert!(
    third - second <= 2 * (second - first),
    "{label}: 深さ {depths:?} で {first} / {second} / {third} 字"
  );
}

#[test]
fn nested_stretched_fences_grow_linearly_with_depth() {
  // 中身が数式軸から上へずれる入れ子 3 形。上限が無いと同じ段数ぶんの増分が段ごとに 1.5〜2 倍になる。深さはどれも
  // 外側の括弧が本文領域の高さ（100pt）に当たる段で、最深は入れ子の上限（`\paren{` の 2 形は 1 重で 2 段）に収まる
  let shapes: [(&str, &str, [usize; 3]); 3] = [
    ("\\binom{", "}{y}", [10, 20, 30]),
    ("\\paren{\\frac{", "}{y}}", [7, 11, 15]),
    ("\\paren{x^{", "}}", [7, 11, 15]),
  ];
  for (open, close, depths) in shapes {
    assert_grows_linearly(open, depths, |depth| {
      return short_page_glyph_count(&format!("${}x{}$\n", open.repeat(depth), close.repeat(depth)), false);
    });
  }
}

#[test]
fn toc_entry_with_nested_binomials_grows_linearly_with_depth() {
  // 目次の行の題目は本文とは別の計測器で組むので、伸縮字形の上限が目次にも届くことを見る。最深は見出しの引数の中で
  // 入れ子の上限に収まる
  assert_grows_linearly("目次", [9, 19, 29], |depth| {
    return short_page_glyph_count(
      &format!("\\section{{${}x{}$}}\n", "\\binom{".repeat(depth), "}{y}".repeat(depth)),
      true,
    );
  });
}

/// 根号記号 √（U+221A）
const RADICAL_SIGN: &str = "\u{221A}";

#[test]
fn radical_vinculum_continues_the_top_of_the_surd_over_the_radicand() {
  let (runs, rules) = first_line_parts("$\\sqrt{x}$\n");

  let surd = run_with_text(&runs, RADICAL_SIGN);
  let radicand = run_with_text(&runs, MATH_X);
  let [rule] = rules.as_slice() else {
    panic!("横線は 1 本のはず: {} 本", rules.len());
  };
  let size = radicand.run.font_size;
  let (surd_top, surd_bottom) = stix_run_ink(&surd.run);
  let thickness = stix_math_length(MathConstant::RadicalRuleThickness, size);
  assert_eq!(surd.run.font_size, size, "根号記号は被根号の段の大きさのまま縦にだけ伸ばす");
  assert_eq!(rule.top, surd.dy + surd_top, "横線の上端は根号記号のインクの上端");
  assert_eq!(rule.top - rule.bottom, thickness);
  assert_eq!(rule.dx, surd.dx + surd.width, "横線は記号の送り幅の位置から");
  assert_eq!(rule.width, radicand.width, "横線は被根号の幅");
  assert_eq!(radicand.dx, rule.dx);
  let (height, depth) = stix_ink_extent(radicand);
  let gap = stix_math_length(MathConstant::RadicalVerticalGap, size);
  let target = height + depth + gap + thickness;
  let excess = ((surd_top - surd_bottom) - target).max(Length::ZERO);
  assert!(excess.is_positive(), "元の √（1187 単位）は 𝑥 の目標を超える（入力の前提）");
  assert_eq!(rule.bottom - radicand.dy, height + gap + excess / 2.0, "余りの半分をギャップへ足す");
}

#[test]
fn tall_radicand_stretches_the_surd_to_cover_it() {
  let (inline_runs, _) = first_line_parts("$\\sqrt{x}$\n");
  let (runs, _) = display_parts("\\begin{equation}\n\\sqrt{\\frac{a}{b}}\n\\end{equation}\n");

  let natural = run_with_text(&inline_runs, RADICAL_SIGN);
  let surd = run_with_text(&runs, RADICAL_SIGN);
  let denominator = run_with_text(&runs, MATH_B);
  assert_ne!(
    surd.run.glyphs[0].gid, natural.run.glyphs[0].gid,
    "表示数式の分数を覆うには元の字形では足りず size variant か glyph assembly になる"
  );
  let (_, surd_bottom) = stix_run_ink(&surd.run);
  let (_, denominator_bottom) = stix_run_ink(&denominator.run);
  assert!(
    surd.dy + surd_bottom <= denominator.dy + denominator_bottom,
    "伸ばした記号は分母のインクの底まで届く"
  );
}

#[test]
fn display_radical_uses_the_display_gap() {
  let (runs, rules) = display_parts("\\begin{equation}\n\\sqrt{x}\n\\end{equation}\n");

  let surd = run_with_text(&runs, RADICAL_SIGN);
  let radicand = run_with_text(&runs, MATH_X);
  let [rule] = rules.as_slice() else {
    panic!("横線は 1 本のはず: {} 本", rules.len());
  };
  let size = radicand.run.font_size;
  let (surd_top, surd_bottom) = stix_run_ink(&surd.run);
  let (height, depth) = stix_ink_extent(radicand);
  let gap = stix_math_length(MathConstant::RadicalDisplayStyleVerticalGap, size);
  let target = height + depth + gap + stix_math_length(MathConstant::RadicalRuleThickness, size);
  let excess = ((surd_top - surd_bottom) - target).max(Length::ZERO);
  assert_eq!(rule.bottom - radicand.dy, height + gap + excess / 2.0);
}

#[test]
fn narrow_degree_sits_right_above_the_surd() {
  let runs = first_line_runs("$\\sqrt[3]{x}$\n");

  let degree = run_with_text(&runs, "3");
  let surd = run_with_text(&runs, RADICAL_SIGN);
  let size = run_with_text(&runs, MATH_X).run.font_size;
  assert_eq!(
    degree.run.font_size,
    stix_scaled_size(MathConstant::ScriptScriptPercentScaleDown, size),
    "指数は scriptscript 段"
  );
  assert!(
    stix_math_length(MathConstant::RadicalKernAfterDegree, size) < -degree.width,
    "STIX の後の kern（−335 単位）は 1 文字の指数の幅より負に大きい（入力の前提）"
  );
  assert_eq!(surd.dx, degree.dx, "後の kern は −指数の幅で止まり、記号は指数の左端から始まる");
}

#[test]
fn wide_degree_pushes_the_surd_right_by_the_kerns() {
  let runs = first_line_runs("$\\sqrt[100]{x}$\n");

  let degree = run_with_text(&runs, "100");
  let surd = run_with_text(&runs, RADICAL_SIGN);
  let size = run_with_text(&runs, MATH_X).run.font_size;
  let after = stix_math_length(MathConstant::RadicalKernAfterDegree, size);
  assert!(after > -degree.width, "3 文字の指数は後の kern より広い（入力の前提）");
  assert_eq!(surd.dx - degree.dx, degree.width + after);
}

#[test]
fn degree_bottom_rises_by_the_percent_of_the_radical_height() {
  let (runs, rules) = first_line_parts("$\\sqrt[3]{x}$\n");

  let degree = run_with_text(&runs, "3");
  let surd = run_with_text(&runs, RADICAL_SIGN);
  let radicand = run_with_text(&runs, MATH_X);
  let [rule] = rules.as_slice() else {
    panic!("横線は 1 本のはず: {} 本", rules.len());
  };
  let size = radicand.run.font_size;
  let (_, surd_bottom) = stix_run_ink(&surd.run);
  let (_, radicand_depth) = stix_ink_extent(radicand);
  let (_, degree_depth) = stix_ink_extent(degree);
  let ascent = rule.top - radicand.dy + stix_math_length(MathConstant::RadicalExtraAscender, size);
  let descent = radicand_depth.max(-(surd_bottom + surd.dy - radicand.dy));
  let (percent, _) = stix_math_constant(MathConstant::RadicalDegreeBottomRaisePercent);
  assert_eq!(
    degree.dy - radicand.dy,
    -descent + (ascent + descent) * (f64::from(percent) / 100.0) + degree_depth,
    "指数のインクの底は 根号の下端 + 根号の高さ × RadicalDegreeBottomRaisePercent"
  );
}

#[test]
fn empty_radical_compiles_with_a_zero_width_vinculum() {
  let (_, rules) = first_line_parts("$\\sqrt{}$\n");

  let [rule] = rules.as_slice() else {
    panic!("横線は 1 本のはず: {} 本", rules.len());
  };
  assert_eq!(rule.width, Length::ZERO);
  TestProject::builder()
    .source_text("$\\sqrt{}$\n")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("空の根号も描画矩形を作れて compile は成功するはず: {:?}", failure.into_report()));
}

/// 上付きを `depth` 段（1 = script 段・2 = scriptscript 段）入れ子にした一番内側へ `inner` を置いた数式のソース
fn in_scripts(inner: &str, depth: usize) -> String {
  return format!("${}{inner}{}$\n", "y^{".repeat(depth), "}".repeat(depth));
}

/// `runs` のうちテキストが `text` の最初のグリフ列の、唯一のグリフの gid
fn sole_gid(runs: &[LineRun], text: &str) -> u32 { return sole_glyph(run_with_text(runs, text)).0; }

#[test]
fn short_radical_in_a_script_takes_the_glyph_of_a_bare_surd() {
  let text_level_surd = sole_gid(&first_line_runs("$\\surd$\n"), RADICAL_SIGN);
  for depth in [1, 2] {
    let bare = sole_gid(&first_line_runs(&in_scripts("\\surd", depth)), RADICAL_SIGN);
    let radical = first_line_runs(&in_scripts("\\sqrt{x}", depth));

    assert_ne!(bare, text_level_surd, "STIX の √ は段ごとに ssty の字形を持つ（テストの前提）: 深さ {depth}");
    assert_eq!(
      sole_gid(&radical, RADICAL_SIGN),
      bare,
      "𝑥 は段の字形で覆えるので、根号記号は裸の √ と同じ字形: 深さ {depth}"
    );
  }
}

#[test]
fn tall_radicand_in_a_script_still_stretches_the_surd() {
  let runs = first_line_runs("$y^{\\sqrt{\\frac{a}{b}}}$\n");
  let script_surd = sole_gid(&first_line_runs(&in_scripts("\\surd", 1)), RADICAL_SIGN);

  let surd = run_with_text(&runs, RADICAL_SIGN);
  let denominator = run_with_text(&runs, MATH_B);
  assert_ne!(
    surd.run.glyphs[0].gid, script_surd,
    "上付きの分数を覆うには √ の ssty の字形では足りず、size variant か glyph assembly になるはず"
  );
  let (_, surd_bottom) = stix_run_ink(&surd.run);
  let (_, denominator_bottom) = stix_run_ink(&denominator.run);
  assert!(
    surd.dy + surd_bottom <= denominator.dy + denominator_bottom,
    "伸ばした記号は分母のインクの底まで届く"
  );
}

#[test]
fn subscript_cuts_in_under_a_base_with_a_bottom_right_kern() {
  let runs = first_line_runs("$f_{n}$\n");

  let base = run_with_text(&runs, MATH_F);
  let sub = run_with_text(&runs, "\u{1D45B}");
  let (gid, _) = sole_glyph(base);
  let size = base.run.font_size;
  // 2 つの補正の高さ: 下付きのインクの頂・基底のインクの底（基底のベースライン基準）。𝑛 は TopLeft の表を持たない
  let sub_top = stix_run_ink(&sub.run).0 + (sub.dy - base.dy);
  let base_bottom = stix_run_ink(&base.run).1;
  let kern = [sub_top, base_bottom]
    .map(|height| return stix_math_kern(gid, MathKernCorner::BottomRight, stix_height_units(height, size)))
    .into_iter()
    .min()
    .expect("高さは 2 つある");
  assert!(kern < 0, "𝑓 の右下は下付きを潜り込ませる（テストの前提）: {kern}");
  assert_eq!(
    sub.dx,
    base.dx + base.width - stix_units(stix_italics_correction(gid), size) + stix_units(kern, size),
    "下付きは補正を除いた位置から math kern ぶんカットインする"
  );
}

/// 数学用イタリックの 𝑊（U+1D44A）
const MATH_W: &str = "\u{1D44A}";

/// グリフ列 `line_run` の最後のグリフの、組版側と独立に測ったインクの上端と下端（グリフ列のベースライン基準）
fn last_glyph_edges(line_run: &LineRun) -> (Length, Length) {
  let glyph = line_run.run.glyphs.last().expect("グリフ列は 1 つ以上のグリフを持つはず");
  let (top, bottom) = stix_glyph_edges(glyph.gid, line_run.run.font_size);
  let rise = stix_units(glyph.y_offset, line_run.run.font_size);
  return (top + rise, bottom + rise);
}

#[test]
fn multi_char_group_base_keeps_the_correction_without_the_math_kern() {
  let runs = first_line_runs("${xf}_{n}$\n");

  let base = run_with_text(&runs, &format!("{MATH_X}{MATH_F}"));
  let sub = run_with_text(&runs, MATH_N);
  let gid = last_gid(base);
  let size = base.run.font_size;
  // 1 字の 𝑓 なら効く math kern（2 つの補正の高さ: 下付きのインクの頂・𝑓 のインクの底）が 0 でないことが前提
  let sub_top = stix_run_ink(&sub.run).0 + (sub.dy - base.dy);
  let kern = [sub_top, last_glyph_edges(base).1]
    .map(|height| return stix_math_kern(gid, MathKernCorner::BottomRight, stix_height_units(height, size)))
    .into_iter()
    .min()
    .expect("高さは 2 つある");
  assert!(kern < 0, "𝑓 の右下は下付きを潜り込ませる（テストの前提）: {kern}");
  // グループは mrow と同じく末尾の字の補正を引き継ぐ。補正入りの幅と補正を別々に sp へ丸めるので 1sp までずれうる
  let expected = base.dx + base.width - stix_units(stix_italics_correction(gid), size);
  assert!(
    (sub.dx - expected).abs().sp() <= 1,
    "下付きは補正ぶん戻すだけで、2 字の基底には math kern を効かせない: {} vs {expected}",
    sub.dx
  );
}

#[test]
fn multi_char_group_base_places_its_superscript_without_the_math_kern() {
  let runs = first_line_runs("${xW}^{2}$\n");

  let base = run_with_text(&runs, &format!("{MATH_X}{MATH_W}"));
  let sup = run_with_text(&runs, "2");
  let gid = last_gid(base);
  let size = base.run.font_size;
  let sup_bottom = stix_run_ink(&sup.run).1 + (sup.dy - base.dy);
  let kern = [sup_bottom, last_glyph_edges(base).0]
    .map(|height| return stix_math_kern(gid, MathKernCorner::TopRight, stix_height_units(height, size)))
    .into_iter()
    .min()
    .expect("高さは 2 つある");
  assert_ne!(kern, 0, "𝑊 の右上は kern を持つ（テストの前提）");
  assert_eq!(sup.dx, base.dx + base.width, "2 字の基底の上付きは右端で、末尾の字の math kern で寄せない");
}

#[test]
fn single_char_group_base_places_scripts_as_the_bare_char() {
  let placement = |source: &str| {
    let runs = first_line_runs(source);
    let base = run_with_text(&runs, MATH_F);
    let sub = run_with_text(&runs, MATH_N);
    let sup = run_with_text(&runs, "2");
    return (sub.dx - base.dx, sub.dy - base.dy, sup.dx - base.dx, sup.dy - base.dy);
  };

  let bare = placement("$f_{n}^{2}$\n");

  assert_eq!(placement("${f}_{n}^{2}$\n"), bare, "1 字のグループは 1 字の基底と同じ（補正も math kern も効く）");
  assert_eq!(placement("${{f}}_{n}^{2}$\n"), bare, "入れ子のグループも中身が 1 字なら同じ");
}

#[test]
fn multi_node_group_keeps_the_correction_without_the_math_kern() {
  // 先頭の明示アキでノードが 2 つになる。補正は末尾の 𝑓 のもの（mrow）で、math kern は 1 字の核だけ
  let runs = first_line_runs("${\\thinspace f}_{n}$\n");

  let base = run_with_text(&runs, MATH_F);
  let sub = run_with_text(&runs, MATH_N);
  let (gid, _) = sole_glyph(base);
  let expected = base.dx + base.width - stix_units(stix_italics_correction(gid), base.run.font_size);
  assert!(
    (sub.dx - expected).abs().sp() <= 1,
    "下付きは 𝑓 の補正ぶん戻すだけで math kern で寄せない: {} vs {expected}",
    sub.dx
  );
}

#[test]
fn superscript_moves_by_the_top_right_kern_of_the_base() {
  let runs = first_line_runs("$W^{2}$\n");

  let base = run_with_text(&runs, MATH_W);
  let sup = run_with_text(&runs, "2");
  let (gid, _) = sole_glyph(base);
  let size = base.run.font_size;
  // 2 つの補正の高さ: 上付きのインクの底・基底のインクの頂。2 は BottomLeft の表を持たない
  let sup_bottom = stix_run_ink(&sup.run).1 + (sup.dy - base.dy);
  let base_top = stix_run_ink(&base.run).0;
  let kern = [sup_bottom, base_top]
    .map(|height| return stix_math_kern(gid, MathKernCorner::TopRight, stix_height_units(height, size)))
    .into_iter()
    .min()
    .expect("高さは 2 つある");
  assert_ne!(kern, 0, "𝑊 の右上は kern を持つ（テストの前提）");
  assert_eq!(sup.dx, base.dx + base.width + stix_units(kern, size), "上付きは基底の右端から math kern ぶん動く");
}

#[test]
fn subscript_kern_uses_the_top_left_table_of_the_script_glyph() {
  let runs = first_line_runs("$f_{x}$\n");

  let base = run_with_text(&runs, MATH_F);
  let sub = run_with_text(&runs, "\u{1D465}");
  let (base_gid, _) = sole_glyph(base);
  let (sub_gid, _) = sole_glyph(sub);
  let base_size = base.run.font_size;
  let sub_size = sub.run.font_size;
  // 下付きのベースラインは基底のベースラインから sub_shift_down 下
  let sub_shift_down = base.dy - sub.dy;
  let sub_top = stix_run_ink(&sub.run).0 + (sub.dy - base.dy);
  let base_bottom = stix_run_ink(&base.run).1;
  let kerns = [sub_top, base_bottom].map(|height| {
    let base_kern = stix_math_kern(base_gid, MathKernCorner::BottomRight, stix_height_units(height, base_size));
    let sub_kern =
      stix_math_kern(sub_gid, MathKernCorner::TopLeft, stix_height_units(height + sub_shift_down, sub_size));
    return (stix_units(base_kern, base_size), stix_units(sub_kern, sub_size));
  });
  assert!(
    kerns.iter().any(|(_, sub_kern)| return *sub_kern != Length::ZERO),
    "script 段の 𝑥 の左上は評価する高さのどれかで kern を持つ（テストの前提）: {kerns:?}"
  );
  let kern = kerns
    .iter()
    .map(|(base_kern, sub_kern)| return *base_kern + *sub_kern)
    .min()
    .expect("高さは 2 つある");
  assert_eq!(
    sub.dx,
    base.dx + base.width - stix_units(stix_italics_correction(base_gid), base_size) + kern,
    "下付きの kern は基底の右下と下付きの左上の和（それぞれのグリフの大きさで換算）の小さい方"
  );
}

#[test]
fn subscript_kern_is_measured_at_the_first_glyph_of_the_subscript() {
  // 補正の高さの一方は下付きの先頭のグリフ 𝑛 のインクの頂で、𝑘 のアセンダを含む下付き全体の頂ではない
  let source = "$f_{nk}$\n";
  let subscript = "\u{1D45B}\u{1D458}";
  // kern の表は縦の配置を変えないので、表の無いフォントで補正の高さを先に測る
  let plain = first_line_runs_with_math_font(source, stix_with_math_kerns(&[], None));
  let base = run_with_text(&plain, MATH_F);
  let sub = run_with_text(&plain, subscript);
  let (gid, _) = sole_glyph(base);
  let size = base.run.font_size;
  let rise = sub.dy - base.dy;
  let first_top = stix_height_units(rise + stix_glyph_edges(sub.run.glyphs[0].gid, sub.run.font_size).0, size);
  let whole_top = stix_height_units(rise + stix_run_ink(&sub.run).0, size);
  let base_bottom = stix_height_units(stix_glyph_edges(gid, size).1, size);
  let font = stix_with_math_kerns(&[(gid, [0, 0, 0], kern_table_splitting([first_top, whole_top], base_bottom))], None);
  let kern = |height: i32| return math_kern_in(&font, gid, MathKernCorner::BottomRight, height);
  let expected = kern(first_top).min(kern(base_bottom));
  assert_ne!(
    expected,
    kern(whole_top).min(kern(base_bottom)),
    "下付き全体の頂で測ると kern が変わる（テストの前提）"
  );

  let runs = first_line_runs_with_math_font(source, font);

  let base = run_with_text(&runs, MATH_F);
  assert_eq!(
    run_with_text(&runs, subscript).dx,
    base.dx + base.width - stix_units(stix_italics_correction(gid), size) + stix_units(expected, size),
    "下付きの補正の高さは先頭のグリフのインクの頂"
  );
}

#[test]
fn superscript_kern_is_measured_at_the_glyph_of_the_base_char() {
  // 補正の高さの一方は基底の字 𝑥 の字形のインクの頂で、結合文字 U+0302 を含むクラスタ全体の頂ではない
  let source = "$x\u{0302}^{2}$\n";
  let text = format!("{MATH_X}\u{0302}");
  let plain = first_line_runs_with_math_font(source, stix_with_math_kerns(&[], None));
  let base = run_with_text(&plain, &text);
  let sup = run_with_text(&plain, "2");
  let gid = base.run.glyphs[0].gid;
  let size = base.run.font_size;
  let char_top = stix_height_units(stix_glyph_edges(gid, size).0, size);
  let whole_top = stix_height_units(stix_run_ink(&base.run).0, size);
  let sup_bottom =
    stix_height_units(sup.dy - base.dy + stix_glyph_edges(sup.run.glyphs[0].gid, sup.run.font_size).1, size);
  let font = stix_with_math_kerns(&[(gid, kern_table_splitting([char_top, whole_top], sup_bottom), [0, 0, 0])], None);
  let kern = |height: i32| return math_kern_in(&font, gid, MathKernCorner::TopRight, height);
  let expected = kern(sup_bottom).min(kern(char_top));
  assert_ne!(
    expected,
    kern(sup_bottom).min(kern(whole_top)),
    "クラスタ全体の頂で測ると kern が変わる（テストの前提）"
  );

  let runs = first_line_runs_with_math_font(source, font);

  let base = run_with_text(&runs, &text);
  assert_eq!(
    run_with_text(&runs, "2").dx,
    base.dx + base.width + stix_units(expected, size),
    "上付きの補正の高さは基底の字の字形のインクの頂"
  );
}

#[test]
fn superscript_kern_is_measured_at_the_ink_bottom_above_the_baseline() {
  // - のインクはベースラインより上にだけある。補正の高さの一方はその実際の底で、ベースライン（深さ 0）に切らない
  let source = "$x^{-}$\n";
  let plain = first_line_runs_with_math_font(source, stix_with_math_kerns(&[], None));
  let base = run_with_text(&plain, MATH_X);
  let sup = run_with_text(&plain, "-");
  let (gid, _) = sole_glyph(base);
  let (sup_gid, _) = sole_glyph(sup);
  let size = base.run.font_size;
  let sup_bottom = stix_glyph_edges(sup_gid, sup.run.font_size).1;
  assert!(sup_bottom > Length::ZERO, "- のインクの底はベースラインより上（テストの前提）");
  let shift = sup.dy - base.dy;
  let signed = stix_height_units(shift + sup_bottom, size);
  let clipped = stix_height_units(shift, size);
  let base_top = stix_height_units(stix_glyph_edges(gid, size).0, size);
  let font = stix_with_math_kerns(&[(gid, kern_table_splitting([signed, clipped], base_top), [0, 0, 0])], None);
  let kern = |height: i32| return math_kern_in(&font, gid, MathKernCorner::TopRight, height);
  let expected = kern(signed).min(kern(base_top));
  assert_ne!(expected, kern(clipped).min(kern(base_top)), "底を 0 に切ると kern が変わる（テストの前提）");

  let runs = first_line_runs_with_math_font(source, font);

  let base = run_with_text(&runs, MATH_X);
  assert_eq!(
    run_with_text(&runs, "-").dx,
    base.dx + base.width + stix_units(expected, size),
    "上付きの補正の高さは先頭のグリフの符号付きのインクの底"
  );
}

/// 結合用サーカムフレックス（U+0302。`\hat` のアクセント記号）
const COMBINING_CIRCUMFLEX: &str = "\u{0302}";

/// STIX Two Math のグリフ `gid` の上付けアクセントの取付点（フォント単位。登録が無ければ `None`）。
#[expect(
  clippy::unwrap_in_result,
  reason = "vendor の STIX Two Math が MathTopAccentAttachment を読める形で持つことはテストの前提で、崩れたら panic で知らせる必要がある"
)]
fn stix_top_accent_attachment(gid: u32) -> Option<i32> {
  let font = stix_math_font();
  let info = font
    .tables()
    .math()
    .and_then(|math| return math.math_glyph_info())
    .expect("MathGlyphInfo を読めるはず");
  return info
    .math_top_accent_attachment()
    .expect("STIX Two Math は MathTopAccentAttachment を持つはず")
    .expect("MathTopAccentAttachment を読めるはず")
    .attachment(GlyphId::new(gid));
}

/// 1 グリフのグリフ列の、上付けアクセントの取付点（グリフ列の原点からの横位置。登録が無ければ基底の既定の送り幅の中央）。
fn expected_attachment(line_run: &LineRun) -> Length {
  let (gid, _) = sole_glyph(line_run);
  let size = line_run.run.font_size;
  return stix_top_accent_attachment(gid)
    .map_or_else(|| return stix_units(stix_advance(gid), size) / 2.0, |units| return stix_units(units, size));
}

#[test]
fn accent_aligns_its_attachment_with_the_attachment_of_a_single_glyph_base() {
  let runs = first_line_runs("$\\hat{x}$\n");

  let base = run_with_text(&runs, MATH_X);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let (base_gid, _) = sole_glyph(base);
  let (accent_gid, _) = sole_glyph(accent);
  assert!(stix_top_accent_attachment(base_gid).is_some(), "𝑥 は取付点を持つ（テストの前提）");
  assert!(
    stix_top_accent_attachment(accent_gid).is_some(),
    "結合用サーカムフレックスは取付点を持つ（テストの前提）"
  );
  assert_eq!(accent.run.font_size, base.run.font_size, "アクセント記号は基底の段の大きさ");
  assert_eq!(accent.dx + expected_attachment(accent), base.dx + expected_attachment(base), "取付点どうしを揃える");
  assert_eq!(
    accent.dy, base.dy,
    "𝑥 のインクの高さ（479）は AccentBaseHeight（480）以下なのでベースラインを揃える"
  );
}

#[test]
fn base_without_an_attachment_takes_half_of_its_advance() {
  let runs = first_line_runs("$\\hat{\\infty}$\n");

  let base = run_with_text(&runs, "\u{221E}");
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let (base_gid, _) = sole_glyph(base);
  assert!(stix_top_accent_attachment(base_gid).is_none(), "∞ は取付点を持たない（テストの前提）");
  assert_eq!(
    accent.dx + expected_attachment(accent),
    base.dx + stix_units(stix_advance(base_gid), base.run.font_size) / 2.0,
    "登録の無いグリフは送り幅の中央（MATH の規定の既定値）"
  );
}

#[test]
fn accent_on_a_compound_base_centers_on_its_advance() {
  let runs = first_line_runs("$\\hat{xy}$\n");

  // 隣り合う Ord のテキストは lowering（`merge_adjacent_atom_text`）が 1 本の run に畳むので、run の分かれ方に依らず
  // アクセント以外のグリフ列の両端から基底の送り幅を測る
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let base_runs: Vec<&LineRun> =
    runs.iter().filter(|line_run| return line_run.run.text != COMBINING_CIRCUMFLEX).collect();
  let (Some(first), Some(last)) = (base_runs.first(), base_runs.last()) else {
    panic!("基底のグリフ列があるはず");
  };
  assert_eq!(
    base_runs.iter().map(|line_run| return line_run.run.glyphs.len()).sum::<usize>(),
    2,
    "基底は 𝑥𝑦 の 2 グリフ（テストの前提）"
  );
  let base_width = last.dx + last.width - first.dx;
  assert_eq!(
    accent.dx + expected_attachment(accent),
    first.dx + base_width / 2.0,
    "複数グリフの基底は送り幅の中央"
  );
}

#[test]
fn accent_over_a_base_taller_than_accent_base_height_rises_by_the_excess() {
  let runs = first_line_runs("$\\hat{t}$\n");

  let base = run_with_text(&runs, "\u{1D461}");
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let (height, _) = stix_ink_extent(base);
  let excess = height - stix_math_length(MathConstant::AccentBaseHeight, base.run.font_size);
  assert!(excess.is_positive(), "𝑡 のインクの高さ（593）は AccentBaseHeight（480）を超える（テストの前提）");
  assert_eq!(accent.dy - base.dy, excess);
}

#[test]
fn nested_accent_rises_over_the_inner_accent() {
  let runs = first_line_runs("$\\hat{\\hat{x}}$\n");

  let base = run_with_text(&runs, MATH_X);
  let accents: Vec<&LineRun> =
    runs.iter().filter(|line_run| return line_run.run.text == COMBINING_CIRCUMFLEX).collect();
  let [inner, outer] = accents.as_slice() else {
    panic!("アクセントは 2 つのはず: {} 個", accents.len());
  };
  let inner_top = stix_run_ink(&inner.run).0 + (inner.dy - base.dy);
  assert_eq!(
    outer.dy - base.dy,
    inner_top - stix_math_length(MathConstant::AccentBaseHeight, base.run.font_size),
    "外側は内側のアクセントの墨の頂を基底の高さとして上げる"
  );
}

#[test]
fn accent_does_not_widen_its_base() {
  let runs = first_line_runs("$\\hat{x}y$\n");

  let x = run_with_text(&runs, MATH_X);
  let y = run_with_text(&runs, MATH_Y);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  assert!(accent.dx > x.dx + x.width, "結合記号の原点は 𝑥 の送り幅より右（テストの前提）");
  assert_eq!(y.dx, x.dx + x.width, "次のアトムは基底の送り幅の直後");
}

#[test]
fn superscript_clears_the_accent() {
  let runs = first_line_runs("$\\hat{x}^{2}$\n");

  let x = run_with_text(&runs, MATH_X);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let sup = run_with_text(&runs, "2");
  let accent_top = stix_run_ink(&accent.run).0 + (accent.dy - x.dy);
  let (_, sup_depth) = stix_ink_extent(sup);
  assert_eq!(
    sup.dy - x.dy,
    expected_superscript_shift(x.run.font_size, false, accent_top, sup_depth),
    "基底のインクの頂はアクセントの頂"
  );
}

#[test]
fn scripts_on_an_accent_start_at_the_base_advance() {
  for source in ["$\\hat{x}^{2}$\n", "$\\hat{x}_{2}$\n"] {
    let runs = first_line_runs(source);

    let x = run_with_text(&runs, MATH_X);
    let script = run_with_text(&runs, "2");
    assert_eq!(
      script.dx,
      x.dx + x.width,
      "アクセント付きの基底はグリフではないのでイタリック補正も math kern も 0: {source}"
    );
  }
}

#[test]
fn accent_in_a_script_is_set_at_the_script_size() {
  let runs = first_line_runs("$y^{\\hat{x}}$\n");

  let y = run_with_text(&runs, MATH_Y);
  let x = run_with_text(&runs, MATH_X);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  assert_eq!(x.run.font_size, stix_scaled_size(MathConstant::ScriptPercentScaleDown, y.run.font_size));
  assert_eq!(accent.run.font_size, x.run.font_size, "アクセント記号は基底と同じ script 段の大きさ");
  assert_eq!(accent.dx + expected_attachment(accent), x.dx + expected_attachment(x));
}

#[test]
fn empty_accent_compiles() {
  TestProject::builder()
    .source_text("$\\hat{}$\n")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("空の基底のアクセントも compile は成功するはず: {:?}", failure.into_report()));
}

#[test]
fn accent_over_a_base_taller_than_the_flattened_height_uses_the_flattened_glyph() {
  let natural = sole_glyph(run_with_text(&first_line_runs("$\\hat{x}$\n"), COMBINING_CIRCUMFLEX)).0;
  let medium = sole_glyph(run_with_text(&first_line_runs("$\\hat{t}$\n"), COMBINING_CIRCUMFLEX)).0;
  let runs = first_line_runs("$\\hat{f}$\n");

  let base = run_with_text(&runs, MATH_F);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let size = base.run.font_size;
  let (height, _) = stix_ink_extent(base);
  assert!(
    height > stix_math_length(MathConstant::FlattenedAccentBaseHeight, size),
    "𝑓 のインクの高さ（711）は FlattenedAccentBaseHeight（656）を超える（テストの前提）"
  );
  assert_eq!(medium, natural, "FlattenedAccentBaseHeight 以下の 𝑡（593）は元の字形");
  assert_ne!(sole_glyph(accent).0, natural, "超えた基底は平たい字形（flac）");
  assert_eq!(
    accent.dy - base.dy,
    height - stix_math_length(MathConstant::AccentBaseHeight, size),
    "上げる量は平たい字形でも同じ規則"
  );
  assert_eq!(
    accent.dx + expected_attachment(accent),
    base.dx + expected_attachment(base),
    "平たい字形も自身の取付点で揃える"
  );
}

/// STIX Two Math のグリフ `gid` の墨の横の中央（グリフの原点からの横位置）の、`font_size` での長さ（組版側と独立に読む）。
fn stix_ink_center_x(gid: u32, font_size: Length) -> Length {
  let extents = stix_math_font()
    .glyph_metrics()
    .extents(GlyphId::new(gid))
    .expect("アクセント記号はインクを読めるはず");
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  return font_size * ((f64::from(extents.x_bearing) + f64::from(extents.width) / 2.0) / f64::from(upem));
}

#[test]
fn mark_without_an_attachment_centers_its_ink_on_the_base_attachment() {
  // STIX の \vec は script / scriptscript 段で ssty の字形（uni20D7.ssty / .ssty2）に替わり、その字形だけ取付点を持たない
  for source in ["$e^{\\vec{v}}$\n", "$e^{e^{\\vec{v}}}$\n"] {
    let runs = first_line_runs(source);

    let base = run_with_text(&runs, "\u{1D463}");
    let arrow = run_with_text(&runs, "\u{20D7}");
    let (base_gid, _) = sole_glyph(base);
    let (arrow_gid, arrow_advance) = sole_glyph(arrow);
    let base_attachment = stix_top_accent_attachment(base_gid).expect("𝑣 の ssty の字形は取付点を持つ（テストの前提）");
    assert!(
      stix_top_accent_attachment(arrow_gid).is_none(),
      "ssty の矢印は取付点を持たない（テストの前提）: {source}"
    );
    assert_eq!(arrow_advance, 0, "結合記号は送り幅 0（テストの前提）: {source}");
    assert_eq!(
      arrow.dx + stix_ink_center_x(arrow_gid, arrow.run.font_size),
      base.dx + stix_units(base_attachment, base.run.font_size),
      "登録の無い記号は墨の中央を基底の取付点に揃える: {source}"
    );
  }
}

/// 数学用イタリックの 𝑗（U+1D457）
const MATH_J: &str = "\u{1D457}";

/// 数学用太字の 𝐢（U+1D422）
const MATH_BOLD_I: &str = "\u{1D422}";

/// 結合用ドット（U+0307。`\dot` のアクセント記号）
const COMBINING_DOT: &str = "\u{0307}";

/// style.toml の `[math].accent_dotless` を `accent_dotless` にして本文 `source` を組版し、最初の行のグリフ列を出現順に返す。
fn first_line_runs_with_accent_dotless(source: &str, accent_dotless: bool) -> Vec<LineRun> {
  let project = TestProject::builder()
    .source_text(source)
    .style_toml(move |table| test_support::set(table, "math", "accent_dotless", accent_dotless))
    .build();
  return first_line_parts_of(&project).0;
}

/// グリフ列の並び（位置とグリフの gid）。2 つの組版が同じ出力かを比べる
fn glyph_layout(runs: &[LineRun]) -> Vec<(Length, Length, Vec<u32>)> {
  return runs
    .iter()
    .map(|line_run| {
      return (line_run.dx, line_run.dy, line_run.run.glyphs.iter().map(|glyph| return glyph.gid).collect());
    })
    .collect();
}

#[test]
fn accent_over_i_and_j_sits_on_the_dotless_glyph_at_the_baseline() {
  for (source, base_text, mark, plain_source) in [
    ("$\\hat{i}$\n", MATH_I, COMBINING_CIRCUMFLEX, "$\\hat{x}$\n"),
    ("$\\vec{j}$\n", MATH_J, COMBINING_RIGHT_ARROW, "$\\vec{x}$\n"),
  ] {
    let dotted = first_line_runs_with_accent_dotless(source, false);
    let natural_mark = sole_gid(&first_line_runs(plain_source), mark);
    let runs = first_line_runs(source);

    let base = run_with_text(&runs, base_text);
    let accent = run_with_text(&runs, mark);
    let size = base.run.font_size;
    let dotted_base = run_with_text(&dotted, base_text);
    assert!(
      stix_ink_extent(dotted_base).0 > stix_math_length(MathConstant::FlattenedAccentBaseHeight, size),
      "ドット付きの字形の頂（665）は FlattenedAccentBaseHeight（656）を超える（テストの前提）: {source}"
    );
    assert_ne!(sole_glyph(base).0, sole_glyph(dotted_base).0, "既定ではドット無しの字形: {source}");
    assert!(
      stix_ink_extent(base).0 <= stix_math_length(MathConstant::AccentBaseHeight, size),
      "ドット無しの字形の頂（476）は AccentBaseHeight（480）以下: {source}"
    );
    assert_eq!(accent.dy, base.dy, "ベースラインを揃える（持ち上げない）: {source}");
    assert_eq!(sole_glyph(accent).0, natural_mark, "平たい字形（flac）にしない: {source}");
    assert_eq!(base.run.text, base_text, "PDF のテキストは元の字のまま（字形だけを替える）: {source}");
  }
}

#[test]
fn accent_over_a_dotless_base_aligns_with_the_dotless_attachment() {
  let dotted = first_line_runs_with_accent_dotless("$\\hat{i}$\n", false);
  let runs = first_line_runs("$\\hat{i}$\n");

  let base = run_with_text(&runs, MATH_I);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let dotless_gid = sole_glyph(base).0;
  let dotted_gid = sole_glyph(run_with_text(&dotted, MATH_I)).0;
  assert!(stix_top_accent_attachment(dotless_gid).is_some(), "ドット無しの 𝑖 は取付点を持つ（テストの前提）");
  assert_ne!(
    stix_top_accent_attachment(dotless_gid),
    stix_top_accent_attachment(dotted_gid),
    "ドット無しの 𝑖 の取付点（180）はドット付き（220）と違う（テストの前提）"
  );
  assert_eq!(
    accent.dx + expected_attachment(accent),
    base.dx + expected_attachment(base),
    "ドット無しの字形の取付点に揃える"
  );
}

#[test]
fn dotless_glyph_follows_the_math_variant_and_the_script_level() {
  let display_dotless = sole_gid(&first_line_runs("$\\hat{i}$\n"), MATH_I);
  for (source, base_text) in [
    ("$\\mathbold{\\hat{i}}$\n", MATH_BOLD_I),
    ("$y^{\\hat{i}}$\n", MATH_I),
  ] {
    let dotted = first_line_runs_with_accent_dotless(source, false);
    let runs = first_line_runs(source);

    let dotless_gid = sole_gid(&runs, base_text);
    assert_ne!(dotless_gid, sole_gid(&dotted, base_text), "その字体・段のドット無しの字形: {source}");
    assert_ne!(dotless_gid, display_dotless, "数式用イタリックの text 段の字形とは別の字形: {source}");
  }
}

#[test]
fn accent_dotless_false_keeps_the_dotted_glyph() {
  let bare = inline_gid("$i$\n", MATH_I);

  let runs = first_line_runs_with_accent_dotless("$\\hat{i}$\n", false);

  assert_eq!(sole_gid(&runs, MATH_I), bare, "style.toml で切ればアクセントの外の 𝑖 と同じ字形");
}

#[test]
fn dotless_option_overrides_the_style_default() {
  let bare = inline_gid("$i$\n", MATH_I);
  let dotless = sole_gid(&first_line_runs("$\\hat{i}$\n"), MATH_I);

  let kept = first_line_runs("$\\dot[dotless=false]{i}$\n");
  let forced_bare_key = first_line_runs_with_accent_dotless("$\\hat[dotless]{i}$\n", false);
  let forced_true = first_line_runs_with_accent_dotless("$\\hat[dotless=true]{i}$\n", false);

  assert_eq!(sole_gid(&kept, MATH_I), bare, "\\dot[dotless=false]{{i}} はドット付き");
  assert!(
    run_with_text(&kept, COMBINING_DOT).dy > run_with_text(&kept, MATH_I).dy,
    "ドット付きの頂の上へ上げる"
  );
  assert_eq!(sole_gid(&forced_bare_key, MATH_I), dotless, "裸のキーは style.toml が false でもドット無し");
  assert_eq!(sole_gid(&forced_true, MATH_I), dotless, "dotless=true も style.toml が false でもドット無し");
}

#[test]
fn dotless_option_on_a_base_without_a_dotless_glyph_changes_nothing() {
  // style.toml で切った下で比べる（既定の true の下では書いても書かなくても同じ dotless なので比べる意味が無い）
  for (with_option, without) in [
    ("$\\hat[dotless]{x}$\n", "$\\hat{x}$\n"),
    ("$\\hat[dotless]{ij}$\n", "$\\hat{ij}$\n"),
    ("$\\hat[dotless]{x^{2}}$\n", "$\\hat{x^{2}}$\n"),
    ("$\\hat[dotless]{\\infty}$\n", "$\\hat{\\infty}$\n"),
  ] {
    let with_runs = first_line_runs_with_accent_dotless(with_option, false);
    let without_runs = first_line_runs_with_accent_dotless(without, false);

    assert_eq!(glyph_layout(&with_runs), glyph_layout(&without_runs), "{with_option} は {without} と同じ出力");
  }
}

#[test]
fn i_and_j_outside_a_single_glyph_base_keep_their_dots() {
  let bare_ij: Vec<u32> = first_line_runs("$ij$\n")
    .iter()
    .flat_map(|line_run| return line_run.run.glyphs.iter().map(|glyph| return glyph.gid))
    .collect();
  let bare_sub = sole_gid(&first_line_runs("$x_{i}$\n"), MATH_I);

  let compound = first_line_runs("$\\hat{ij}$\n");
  let scripted = first_line_runs("$\\hat{x}_{i}$\n");

  let compound_gids: Vec<u32> = compound
    .iter()
    .filter(|line_run| return line_run.run.text != COMBINING_CIRCUMFLEX)
    .flat_map(|line_run| return line_run.run.glyphs.iter().map(|glyph| return glyph.gid))
    .collect();
  assert_eq!(compound_gids, bare_ij, "複数グリフの基底の 𝑖𝑗 はドット付き");
  assert_eq!(sole_gid(&scripted, MATH_I), bare_sub, "アクセントの外の下付きの 𝑖 はドット付き");
}

#[test]
fn nested_accent_makes_only_the_inner_base_dotless() {
  let dotless = sole_gid(&first_line_runs("$\\hat{i}$\n"), MATH_I);

  let runs = first_line_runs("$\\hat{\\hat{i}}$\n");

  assert_eq!(sole_gid(&runs, MATH_I), dotless, "内側の基底は 1 グリフなのでドット無し");
}

/// 右向きの結合矢印（U+20D7。`\overrightarrow` の記号）
const COMBINING_RIGHT_ARROW: &str = "\u{20D7}";

/// STIX Two Math のグリフ `gid` の横方向の size variant（グリフ ID, `advanceMeasurement`）を小さい順に、組版側と独立に読む。
fn stix_horizontal_variants(gid: u32) -> Vec<(u32, i64)> {
  let font = stix_math_font();
  let variants = font
    .tables()
    .math()
    .and_then(|math| return math.math_variants())
    .expect("MathVariants を読めるはず");
  let construction = variants
    .glyph_construction(GlyphId::new(gid), StretchAxis::Horizontal)
    .expect("横方向の伸縮を持つはず");
  return construction
    .math_glyph_variant_records()
    .iter()
    .map(|record| return (record.variant_glyph().to_u32(), i64::from(record.advance_measurement().to_u16())))
    .collect();
}

/// STIX Two Math のグリフ `gid` のインクの幅（フォント単位）を組版側と独立に読む。
fn stix_glyph_ink_width(gid: u32) -> i64 {
  let extents = stix_math_font()
    .glyph_metrics()
    .extents(GlyphId::new(gid))
    .expect("記号のグリフはインクを読めるはず");
  #[expect(clippy::cast_possible_truncation, reason = "STIX Two Math のインクの幅は整数のフォント単位")]
  let width = extents.width.round() as i64;
  return width;
}

/// 長さ `length` の、`font_size` でのフォント単位（組版側と同じ切り上げ。伸ばす目標の換算）。
fn stix_ceil_units(length: Length, font_size: Length) -> i64 {
  let (_, upem) = stix_math_constant(MathConstant::AxisHeight);
  #[expect(clippy::cast_possible_truncation, reason = "数式 1 つの幅のフォント単位で i64 に収まる")]
  let units = (length.ratio(font_size) * f64::from(upem)).ceil() as i64;
  return units;
}

/// `runs` のうちテキストが `excluded` のどれでもないグリフ列（アクセント・上下線の基底）の、左端の位置と送り幅。
///
/// 隣り合う Ord のテキストは lowering が 1 本の run に畳むので、run の分かれ方に依らず両端から測る。
fn base_span(runs: &[LineRun], excluded: &[&str]) -> (Length, Length) {
  let base_runs: Vec<&LineRun> =
    runs.iter().filter(|line_run| return !excluded.contains(&line_run.run.text.as_str())).collect();
  let (Some(first), Some(last)) = (base_runs.first(), base_runs.last()) else {
    panic!("基底のグリフ列があるはず");
  };
  return (first.dx, last.dx + last.width - first.dx);
}

#[test]
fn wide_accent_covers_the_base_with_the_smallest_horizontal_variant() {
  let natural = sole_glyph(run_with_text(&first_line_runs("$\\hat{x}$\n"), COMBINING_CIRCUMFLEX)).0;
  let runs = first_line_runs("$\\widehat{xyz}$\n");

  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let (base_x, base_width) = base_span(&runs, &[COMBINING_CIRCUMFLEX]);
  let size = accent.run.font_size;
  let target = stix_ceil_units(base_width, size);
  let (expected, _) = stix_horizontal_variants(natural)
    .into_iter()
    .find(|&(_, measurement)| return measurement >= target)
    .expect("𝑥𝑦𝑧 の送り幅を覆う size variant があるはず（テストの前提）");
  let (gid, _) = sole_glyph(accent);
  assert!(stix_glyph_ink_width(natural) < target, "元の字形のインクの幅では 𝑥𝑦𝑧 を覆えない（テストの前提）");
  assert_eq!(gid, expected, "目標を覆う最小の size variant");
  assert_eq!(size, run_with_text(&first_line_runs("$x$\n"), MATH_X).run.font_size, "フォントサイズは変えない");
  assert_eq!(
    accent.dx + stix_ink_center_x(gid, size),
    base_x + base_width / 2.0,
    "取付点の無い variant は墨の中央を、複数グリフの基底の送り幅の中央に揃える"
  );
}

#[test]
fn longer_base_stretches_the_arrow_only_horizontally() {
  let short = first_line_runs("$\\overrightarrow{ab}$\n");
  let long = first_line_runs("$\\overrightarrow{abab}$\n");

  let short_arrow = run_with_text(&short, COMBINING_RIGHT_ARROW);
  let long_arrow = run_with_text(&long, COMBINING_RIGHT_ARROW);
  assert_eq!(short_arrow.run.glyphs.len(), 1, "𝑎𝑏 は size variant で覆う（テストの前提）");
  assert_eq!(long_arrow.run.glyphs.len(), 1, "𝑎𝑏𝑎𝑏 も size variant で覆う（テストの前提）");
  assert!(long_arrow.width > short_arrow.width, "長い基底では矢印が広い");
  assert_eq!(long_arrow.run.font_size, short_arrow.run.font_size, "フォントサイズは変えない");
  assert_eq!(
    stix_run_ink(&long_arrow.run),
    stix_run_ink(&short_arrow.run),
    "検証フォントの矢印の size variant はどれも同じ縦の範囲なので、インクの上端・下端も同じ（テストの前提）"
  );
  assert_eq!(long_arrow.dy, short_arrow.dy, "同じ高さの基底なので縦の位置も同じ");
}

#[test]
fn very_long_arrow_is_assembled_as_one_character() {
  let natural = sole_glyph(run_with_text(&first_line_runs("$\\vec{x}$\n"), COMBINING_RIGHT_ARROW)).0;
  let runs = first_line_runs("$\\overrightarrow{abcdefgh}$\n");

  let arrow = run_with_text(&runs, COMBINING_RIGHT_ARROW);
  let (base_x, base_width) = base_span(&runs, &[COMBINING_RIGHT_ARROW]);
  let (_, largest) = *stix_horizontal_variants(natural).last().expect("size variant があるはず（テストの前提）");
  assert!(
    stix_ceil_units(base_width, arrow.run.font_size) > largest,
    "基底は最大の size variant より広い（テストの前提）"
  );
  assert!(arrow.run.glyphs.len() > 1, "glyph assembly で組む");
  for glyph in &arrow.run.glyphs {
    assert_eq!(glyph.range, 0..COMBINING_RIGHT_ARROW.len(), "全パーツが 1 字のクラスタ");
    assert_eq!((glyph.x_offset, glyph.y_offset), (0, 0), "パーツは送り幅で横に並べる");
  }
  assert!(arrow.width >= base_width, "組み上がりは基底の送り幅を覆う");
  assert_eq!(
    arrow.dx + arrow.width / 2.0,
    base_x + base_width / 2.0,
    "組み上がりの送り幅の中央を基底の中央に揃える"
  );
}

#[test]
fn widest_hat_falls_back_to_the_largest_variant() {
  let natural = sole_glyph(run_with_text(&first_line_runs("$\\hat{x}$\n"), COMBINING_CIRCUMFLEX)).0;
  let runs = first_line_runs("$\\widehat{abcdefgh}$\n");

  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let (_, base_width) = base_span(&runs, &[COMBINING_CIRCUMFLEX]);
  let (largest, measurement) = *stix_horizontal_variants(natural).last().expect("size variant があるはず");
  assert!(
    stix_ceil_units(base_width, accent.run.font_size) > measurement,
    "基底は最大の size variant より広い（テストの前提）"
  );
  assert_eq!(
    sole_glyph(accent).0,
    largest,
    "glyph assembly を持たない記号（検証フォントのサーカムフレックス。テストの前提）は最大の size variant"
  );
}

#[test]
fn wide_accent_does_not_widen_its_base() {
  let runs = first_line_runs("$\\overrightarrow{x}y$\n");

  let x = run_with_text(&runs, MATH_X);
  let y = run_with_text(&runs, MATH_Y);
  let arrow = run_with_text(&runs, COMBINING_RIGHT_ARROW);
  assert!(arrow.width > x.width, "矢印は 𝑥 より広い（テストの前提）");
  assert_eq!(y.dx, x.dx + x.width, "次のアトムは基底の送り幅の直後");
}

#[test]
fn narrow_base_keeps_the_fixed_accent_glyph_with_flac() {
  let natural = sole_glyph(run_with_text(&first_line_runs("$\\hat{x}$\n"), COMBINING_CIRCUMFLEX)).0;
  let fixed = first_line_runs("$\\hat{|}$\n");
  let wide = first_line_runs("$\\widehat{|}$\n");

  let base = run_with_text(&wide, "|");
  let size = base.run.font_size;
  let (height, _) = stix_ink_extent(base);
  assert!(
    stix_ceil_units(base.width, size) <= stix_glyph_ink_width(natural),
    "｜の送り幅は元の字形のインクの幅以下（テストの前提）"
  );
  assert!(
    height > stix_math_length(MathConstant::FlattenedAccentBaseHeight, size),
    "｜のインクの高さは FlattenedAccentBaseHeight を超える（テストの前提）"
  );
  let fixed_accent = run_with_text(&fixed, COMBINING_CIRCUMFLEX);
  let wide_accent = run_with_text(&wide, COMBINING_CIRCUMFLEX);
  assert_ne!(
    sole_glyph(wide_accent).0,
    natural,
    "検証フォントは flac を持つので、背の高い基底では平たい字形（テストの前提）"
  );
  assert_eq!(sole_glyph(wide_accent).0, sole_glyph(fixed_accent).0, "狭い基底では \\hat と同じ字形");
  assert_eq!((wide_accent.dx, wide_accent.dy), (fixed_accent.dx, fixed_accent.dy), "位置も \\hat と同じ");
}

#[test]
fn wide_accent_over_a_tall_base_rises_by_the_excess() {
  let runs = first_line_runs("$\\widehat{tt}$\n");

  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let base = runs
    .iter()
    .find(|line_run| return line_run.run.text != COMBINING_CIRCUMFLEX)
    .expect("基底のグリフ列があるはず");
  let (height, _) = stix_ink_extent(base);
  assert_eq!(
    accent.dy - base.dy,
    height - stix_math_length(MathConstant::AccentBaseHeight, base.run.font_size),
    "AccentBaseHeight を超えた分だけ上げる（\\hat と同じ規則）"
  );
}

#[test]
fn superscript_clears_the_wide_accent() {
  let runs = first_line_runs("$\\widehat{xy}^{2}$\n");

  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let base = runs
    .iter()
    .find(|line_run| return line_run.run.text.starts_with(MATH_X))
    .expect("基底のグリフ列があるはず");
  let sup = run_with_text(&runs, "2");
  let accent_top = stix_run_ink(&accent.run).0 + (accent.dy - base.dy);
  let (_, sup_depth) = stix_ink_extent(sup);
  assert_eq!(
    sup.dy - base.dy,
    expected_superscript_shift(base.run.font_size, false, accent_top, sup_depth),
    "上付きは全体に付き、基底のインクの頂はアクセントの頂"
  );
}

#[test]
fn wide_accent_in_a_script_is_set_at_the_script_size() {
  let runs = first_line_runs("$y^{\\widehat{ab}}$\n");

  let y = run_with_text(&runs, MATH_Y);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  assert_eq!(accent.run.font_size, stix_scaled_size(MathConstant::ScriptPercentScaleDown, y.run.font_size));
}

#[test]
fn empty_wide_accents_compile() {
  TestProject::builder()
    .source_text("$\\widehat{}\\overrightarrow{}$\n")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("空の基底の広幅アクセントも compile は成功するはず: {:?}", failure.into_report()));
}

/// 数学用イタリックの 𝑔（U+1D454。深さを持つ基底）
const MATH_G: &str = "\u{1D454}";

/// 本文 `source` を組版し、最初の行の箱がベースラインより上・下へ出る最大の量（高さ, 深さ）を返す。
fn first_line_box_extent(source: &str) -> (Length, Length) {
  let laid_out = TestProject::builder().source_text(source).build().laid_out();
  let line = laid_out
    .pages
    .iter()
    .flat_map(|page| return page.blocks.iter())
    .find_map(|block| match block {
      PlacedBlock::Line { line, .. } => return Some(line),
      _ => return None,
    })
    .expect("本文の行が 1 つはあるはず");
  let height = line
    .boxes
    .iter()
    .map(|placed| return placed.dy + placed.hbox.height)
    .fold(Length::ZERO, Length::max);
  let depth = line.boxes.iter().map(|placed| return placed.hbox.depth - placed.dy).fold(Length::ZERO, Length::max);
  return (height, depth);
}

#[test]
fn overline_sits_the_vertical_gap_above_the_base_ink() {
  let (runs, rules) = first_line_parts("$\\overline{x}$\n");

  let x = run_with_text(&runs, MATH_X);
  let size = x.run.font_size;
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let (height, _) = stix_ink_extent(x);
  assert_eq!(rule.bottom - x.dy, height + stix_math_length(MathConstant::OverbarVerticalGap, size));
  assert_eq!(rule.top - rule.bottom, stix_math_length(MathConstant::OverbarRuleThickness, size));
  assert_eq!((rule.dx, rule.width), (x.dx, x.width), "罫は基底の送り幅いっぱい");
}

#[test]
fn underline_sits_the_vertical_gap_below_the_base_ink() {
  let (runs, rules) = first_line_parts("$\\underline{g}$\n");

  let g = run_with_text(&runs, MATH_G);
  let size = g.run.font_size;
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let (_, depth) = stix_ink_extent(g);
  assert!(depth.is_positive(), "𝑔 はベースラインより下にインクを持つ（テストの前提）");
  assert_eq!(rule.top - g.dy, -(depth + stix_math_length(MathConstant::UnderbarVerticalGap, size)));
  assert_eq!(rule.top - rule.bottom, stix_math_length(MathConstant::UnderbarRuleThickness, size));
  assert_eq!((rule.dx, rule.width), (g.dx, g.width), "罫は基底の送り幅いっぱい");
}

#[test]
fn bars_reserve_the_extra_ascender_and_descender() {
  let size = run_with_text(&first_line_runs("$x$\n"), MATH_X).run.font_size;
  let (over_runs, over_rules) = first_line_parts("$\\overline{x}$\n");
  let (under_runs, under_rules) = first_line_parts("$\\underline{x}$\n");

  let (over_height, _) = first_line_box_extent("$\\overline{x}$\n");
  let (_, under_depth) = first_line_box_extent("$\\underline{x}$\n");
  let over_x = run_with_text(&over_runs, MATH_X);
  let under_x = run_with_text(&under_runs, MATH_X);
  // 検証フォントでは罫線の上端 + 余白がフォントの ascender を、罫線の下端 + 余白が descender を超えるので、余白が箱に
  // 入ったことが行の箱の高さ・深さに現れる（テストの前提）
  assert_eq!(
    over_height,
    over_rules[0].top - over_x.dy + stix_math_length(MathConstant::OverbarExtraAscender, size),
    "上線の上に OverbarExtraAscender"
  );
  assert_eq!(
    under_depth,
    -(under_rules[0].bottom - under_x.dy) + stix_math_length(MathConstant::UnderbarExtraDescender, size),
    "下線の下に UnderbarExtraDescender"
  );
}

#[test]
fn nested_overline_measures_the_gap_from_the_inner_rule() {
  let (runs, rules) = first_line_parts("$\\overline{\\overline{x}}$\n");

  let x = run_with_text(&runs, MATH_X);
  let [inner, outer] = rules.as_slice() else {
    panic!("罫は 2 本のはず: {} 本", rules.len());
  };
  assert_eq!(
    outer.bottom - inner.top,
    stix_math_length(MathConstant::OverbarVerticalGap, x.run.font_size),
    "外側の罫は内側の罫の上端（墨）からギャップ上。余白は墨に数えない"
  );
}

#[test]
fn accent_over_an_overline_rises_over_the_rule() {
  let (runs, rules) = first_line_parts("$\\hat{\\overline{x}}$\n");

  let x = run_with_text(&runs, MATH_X);
  let accent = run_with_text(&runs, COMBINING_CIRCUMFLEX);
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  assert_eq!(
    accent.dy - x.dy,
    (rule.top - x.dy) - stix_math_length(MathConstant::AccentBaseHeight, x.run.font_size),
    "アクセントは罫の上端を基底のインクの頂として上げる"
  );
}

#[test]
fn overline_spans_a_compound_base() {
  let (runs, rules) = first_line_parts("$\\overline{a+b}$\n");

  let (base_x, base_width) = base_span(&runs, &[]);
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  assert_eq!((rule.dx, rule.width), (base_x, base_width), "罫は演算子のアキを含む基底の送り幅いっぱい");
}

#[test]
fn bars_do_not_widen_their_base() {
  for source in ["$\\overline{x}y$\n", "$\\underline{x}y$\n"] {
    let runs = first_line_runs(source);

    let x = run_with_text(&runs, MATH_X);
    let y = run_with_text(&runs, MATH_Y);
    assert_eq!(y.dx, x.dx + x.width, "{source}: 次のアトムは基底の送り幅の直後");
  }
}

#[test]
fn superscript_clears_the_overline() {
  let (runs, rules) = first_line_parts("$\\overline{x}^{2}$\n");

  let x = run_with_text(&runs, MATH_X);
  let sup = run_with_text(&runs, "2");
  let [rule] = rules.as_slice() else {
    panic!("罫は 1 本のはず: {} 本", rules.len());
  };
  let (_, sup_depth) = stix_ink_extent(sup);
  assert_eq!(
    sup.dy - x.dy,
    expected_superscript_shift(x.run.font_size, false, rule.top - x.dy, sup_depth),
    "上付きは全体に付き、基底のインクの頂は罫の上端"
  );
}

#[test]
fn empty_bars_compile_with_zero_width_rules() {
  let (_, rules) = first_line_parts("$\\overline{}\\underline{}$\n");

  assert_eq!(rules.len(), 2, "罫は 2 本");
  assert!(rules.iter().all(|rule| return rule.width == Length::ZERO), "空の基底の罫は幅 0");
}

/// 伸縮括弧のコマンドと、左右の括弧の字
const FENCES: [(&str, &str, &str); 8] = [
  ("paren", "(", ")"),
  ("bracket", "[", "]"),
  ("brace", "{", "}"),
  ("abs", "|", "|"),
  ("norm", "\u{2016}", "\u{2016}"),
  ("anglebracket", "\u{27E8}", "\u{27E9}"),
  ("floor", "\u{230A}", "\u{230B}"),
  ("ceil", "\u{2308}", "\u{2309}"),
];

/// グリフ列のうち、左の括弧（テキストが `open` の最初のもの）と右の括弧（テキストが `close` の最後のもの）。
///
/// `\abs` / `\norm` は左右が同じ字なので出現順で分ける。
fn fence_pair<'a>(runs: &'a [LineRun], open: &str, close: &str) -> (&'a LineRun, &'a LineRun) {
  let left = runs.iter().find(|line_run| return line_run.run.text == open).expect("左の括弧があるはず");
  let right = runs.iter().rev().find(|line_run| return line_run.run.text == close).expect("右の括弧があるはず");
  return (left, right);
}

/// インライン数式の本体（text 段）のフォントサイズ
fn inline_math_size() -> Length { return run_with_text(&first_line_runs("$x$\n"), MATH_X).run.font_size; }

#[test]
fn fence_covers_a_fraction_and_centers_on_the_math_axis() {
  let text_size = inline_math_size();
  for (command, open, close) in FENCES {
    let source = format!("$\\{command}{{\\frac{{a}}{{b}}}}$\n");
    let runs = first_line_runs(&source);

    let numerator = run_with_text(&runs, MATH_A);
    let denominator = run_with_text(&runs, MATH_B);
    let body_top = numerator.dy + stix_ink_extent(numerator).0;
    let body_bottom = denominator.dy - stix_ink_extent(denominator).1;
    let (left, right) = fence_pair(&runs, open, close);
    for delimiter in [left, right] {
      let size = delimiter.run.font_size;
      assert_eq!(size, text_size, "括弧はフォントサイズを変えずに伸ばすはず: {source}");
      let (top, bottom) = stix_run_ink(&delimiter.run);
      let axis = stix_math_length(MathConstant::AxisHeight, size);
      let center = delimiter.dy + (top + bottom) / 2.0;
      assert!(
        (center - axis).abs() <= Length::from_sp(1),
        "括弧のインクの縦中央 {center:?} が数式軸 {axis:?} に載るはず: {source}"
      );
      // size variant は advanceMeasurement で選ぶので、インクはそれより 0.01em 未満だけ短いことがある
      let slack = size * 0.01;
      assert!(delimiter.dy + top + slack >= body_top, "括弧は分子のインクの頂まで届くはず: {source}");
      assert!(delimiter.dy + bottom - slack <= body_bottom, "括弧は分母のインクの底まで届くはず: {source}");
    }
  }
}

#[test]
fn display_fence_grows_past_the_natural_delimiter() {
  for (command, open, close) in FENCES {
    let natural = first_line_runs(&format!("$\\{command}{{x}}$\n"));
    let (runs, _) =
      display_parts(&format!("\\begin{{equation}}\n\\{command}{{\\frac{{a}}{{b}}}}\n\\end{{equation}}\n"));

    let (natural_left, _) = fence_pair(&natural, open, close);
    let (left, right) = fence_pair(&runs, open, close);
    let (natural_top, natural_bottom) = stix_run_ink(&natural_left.run);
    for delimiter in [left, right] {
      let (top, bottom) = stix_run_ink(&delimiter.run);
      assert!(
        top - bottom > natural_top - natural_bottom,
        "表示数式の分数を覆うには元の字形では足りず、縦に伸びるはず: \\{command}"
      );
      assert_eq!(
        delimiter.run.font_size, natural_left.run.font_size,
        "伸ばしてもフォントサイズは変えない: \\{command}"
      );
    }
  }
}

#[test]
fn short_fence_body_keeps_the_natural_delimiter() {
  for ((command, open, close), (bare_open, bare_close)) in FENCES.into_iter().zip(BARE_FENCES) {
    let fenced = first_line_runs(&format!("$\\{command}{{x}}$\n"));
    let bare = first_line_runs(&format!("${bare_open} x{bare_close}$\n"));

    let (left, right) = fence_pair(&fenced, open, close);
    // 裸の `\{ x\}` は 1 本のグリフ列に組まれるので、裸の括弧は列の先頭・末尾のグリフで比べる
    let bare_left =
      bare.iter().find(|line_run| return line_run.run.text.starts_with(open)).expect("左の括弧があるはず");
    let bare_right = bare
      .iter()
      .rev()
      .find(|line_run| return line_run.run.text.ends_with(close))
      .expect("右の括弧があるはず");
    assert_eq!(
      sole_glyph(left).0,
      bare_left.run.glyphs.first().expect("左の括弧のグリフ").gid,
      "𝑥 は元の左の括弧で覆えるので字形を替えない: \\{command}"
    );
    assert_eq!(
      sole_glyph(right).0,
      bare_right.run.glyphs.last().expect("右の括弧のグリフ").gid,
      "𝑥 は元の右の括弧で覆えるので字形を替えない: \\{command}"
    );
  }
}

#[test]
fn fence_body_sits_between_the_delimiters_without_gaps() {
  let runs = first_line_runs("$\\paren{x}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  let body = run_with_text(&runs, MATH_X);
  assert_eq!(body.dx, left.dx + left.width, "中身は左の括弧の送り幅の直後から");
  assert_eq!(right.dx, body.dx + body.width, "右の括弧は中身の送り幅の直後から");
}

#[test]
fn fence_in_a_superscript_is_set_at_the_script_size() {
  let runs = first_line_runs("$y^{\\paren{\\frac{a}{b}}}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  let script_size = stix_scaled_size(MathConstant::ScriptPercentScaleDown, inline_math_size());
  assert_eq!(left.run.font_size, script_size, "上付きの中の括弧は上付きの段の大きさ");
  assert_eq!(right.run.font_size, script_size, "上付きの中の括弧は上付きの段の大きさ");
}

#[test]
fn nested_fence_is_at_least_as_tall_as_the_inner_fence() {
  let (runs, _) = display_parts("\\begin{equation}\n\\paren{\\paren{\\frac{a}{b}}}\n\\end{equation}\n");

  let opens: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == "(").collect();
  let [outer, inner] = opens.as_slice() else {
    panic!("左の括弧は外側と内側の 2 つのはず: {} 個", opens.len());
  };
  let (outer_top, outer_bottom) = stix_run_ink(&outer.run);
  let (inner_top, inner_bottom) = stix_run_ink(&inner.run);
  assert!(
    outer.dy + outer_top + Length::from_sp(1) >= inner.dy + inner_top
      && outer.dy + outer_bottom - Length::from_sp(1) <= inner.dy + inner_bottom,
    "外側の括弧は内側の括弧のインクを覆うはず"
  );
}

#[test]
fn empty_fence_compiles_with_the_delimiters_side_by_side() {
  let runs = first_line_runs("$\\paren{}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  assert_eq!(right.dx, left.dx + left.width, "空の中身は幅 0");
}

/// 伸縮括弧 `left` / `right` の間にある中間の区切りの縦棒（テキストが `|` のグリフ列）を出現順に返す
fn fence_dividers<'a>(runs: &'a [LineRun], left: &LineRun, right: &LineRun) -> Vec<&'a LineRun> {
  return runs
    .iter()
    .filter(|line_run| return line_run.run.text == "|" && line_run.dx > left.dx && line_run.dx < right.dx)
    .collect();
}

/// グリフ列の gid を出現順に返す
fn glyph_ids(line_run: &LineRun) -> Vec<u32> {
  return line_run.run.glyphs.iter().map(|glyph| return glyph.gid).collect();
}

#[test]
fn fence_divider_covers_the_body_and_centers_on_the_math_axis() {
  let text_size = inline_math_size();
  for (command, open, close) in FENCES {
    let source = format!("$\\{command}{{\\frac{{a}}{{b}} \\given d \\neq 0}}$\n");
    let runs = first_line_runs(&source);

    let numerator = run_with_text(&runs, MATH_A);
    let denominator = run_with_text(&runs, MATH_B);
    let body_top = numerator.dy + stix_ink_extent(numerator).0;
    let body_bottom = denominator.dy - stix_ink_extent(denominator).1;
    let (left, right) = fence_pair(&runs, open, close);
    let runs_dividers = fence_dividers(&runs, left, right);
    let [divider] = runs_dividers.as_slice() else {
      panic!("括弧の間に縦棒が 1 本あるはず: {source}");
    };
    let size = divider.run.font_size;
    assert_eq!(size, text_size, "縦棒はフォントサイズを変えずに伸ばすはず: {source}");
    let (top, bottom) = stix_run_ink(&divider.run);
    let axis = stix_math_length(MathConstant::AxisHeight, size);
    let center = divider.dy + (top + bottom) / 2.0;
    assert!(
      (center - axis).abs() <= Length::from_sp(1),
      "縦棒のインクの縦中央 {center:?} が数式軸 {axis:?} に載るはず: {source}"
    );
    // size variant は advanceMeasurement で選ぶので、インクはそれより 0.01em 未満だけ短いことがある
    let slack = size * 0.01;
    assert!(divider.dy + top + slack >= body_top, "縦棒は分子のインクの頂まで届くはず: {source}");
    assert!(divider.dy + bottom - slack <= body_bottom, "縦棒は分母のインクの底まで届くはず: {source}");
  }
}

#[test]
fn two_dividers_in_one_fence_stretch_alike() {
  let runs = first_line_runs("$\\paren{a \\given \\frac{b}{c} \\given d}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  let runs_dividers = fence_dividers(&runs, left, right);
  let [first, second] = runs_dividers.as_slice() else {
    panic!("括弧の間に縦棒が 2 本あるはず");
  };
  assert_eq!(glyph_ids(first), glyph_ids(second), "同じ括弧の縦棒は同じ字形");
  assert_eq!(first.dy, second.dy, "同じ括弧の縦棒は同じ高さに置く");
}

#[test]
fn nested_divider_stretches_to_its_innermost_fence() {
  let runs = first_line_runs("$\\paren{a \\given \\bracket{\\frac{b}{c} \\given d}}$\n");
  let alone = first_line_runs("$\\bracket{\\frac{b}{c} \\given d}$\n");

  let (left, right) = fence_pair(&runs, "(", ")");
  let runs_dividers = fence_dividers(&runs, left, right);
  let [outer, inner] = runs_dividers.as_slice() else {
    panic!("外側と内側の縦棒が 1 本ずつあるはず");
  };
  let (inner_left, _) = fence_pair(&runs, "[", "]");
  let (alone_left, alone_right) = fence_pair(&alone, "[", "]");
  let alone_dividers = fence_dividers(&alone, alone_left, alone_right);
  let [alone_divider] = alone_dividers.as_slice() else {
    panic!("単独の内側の括弧に縦棒が 1 本あるはず");
  };
  assert_eq!(glyph_ids(inner), glyph_ids(alone_divider), "内側の縦棒は内側の括弧の高さで伸びる");
  assert_eq!(
    (inner.dx - inner_left.dx, inner.dy),
    (alone_divider.dx - alone_left.dx, alone_divider.dy),
    "内側の縦棒は内側の括弧を単独で組んだときと同じ位置"
  );
  let (outer_top, outer_bottom) = stix_run_ink(&outer.run);
  let (inner_top, inner_bottom) = stix_run_ink(&inner_left.run);
  assert!(
    outer.dy + outer_top + Length::from_sp(1) >= inner_left.dy + inner_top
      && outer.dy + outer_bottom - Length::from_sp(1) <= inner_left.dy + inner_bottom,
    "外側の縦棒は内側の括弧のインクを覆う"
  );
}

#[test]
fn short_divider_takes_the_spacing_of_mid_and_the_glyph_of_bare_bar() {
  let given = first_line_runs("$\\paren{a \\given b}$\n");
  let mid = first_line_runs("$(a \\mid b)$\n");
  let bare = first_line_runs("$|$\n");

  // 𝑎 の右端 → 縦棒の左端、縦棒の右端 → 𝑏 の左端の間隔
  let gaps = |runs: &[LineRun], bar: &str| {
    let a = runs.iter().find(|line_run| return line_run.run.text.contains(MATH_A)).expect("𝑎 があるはず");
    let bar = run_with_text(runs, bar);
    let b = runs.iter().find(|line_run| return line_run.run.text.starts_with(MATH_B)).expect("𝑏 があるはず");
    return (bar.dx - (a.dx + a.width), b.dx - (bar.dx + bar.width));
  };
  assert_eq!(gaps(&given, "|"), gaps(&mid, "\u{2223}"), "区切りの前後は \\mid と同じアキ");
  let (left, right) = fence_pair(&given, "(", ")");
  let given_dividers = fence_dividers(&given, left, right);
  let [divider] = given_dividers.as_slice() else {
    panic!("括弧の間に縦棒が 1 本あるはず");
  };
  assert_eq!(
    sole_glyph(divider).0,
    sole_glyph(run_with_text(&bare, "|")).0,
    "低い中身の縦棒は直接入力の | と同じ字形"
  );
}

/// [`FENCES`] と同じ順の、左右の括弧を数式に裸で書く形（`[ ] { }` は構造文字なのでエスケープ、`‖` `⟨⟩` `⌊⌋` `⌈⌉` は記号コマンド。`|` は直接入力）
const BARE_FENCES: [(&str, &str); 8] = [
  ("(", ")"),
  ("\\[", "\\]"),
  ("\\{", "\\}"),
  ("|", "|"),
  ("\\Vert", "\\Vert"),
  ("\\langle", "\\rangle"),
  ("\\lfloor", "\\rfloor"),
  ("\\lceil", "\\rceil"),
];

#[test]
fn short_fence_in_a_script_takes_the_glyphs_of_bare_delimiters() {
  let text_level_paren = sole_gid(&first_line_runs("$(x)$\n"), "(");
  for depth in [1, 2] {
    let script_paren = sole_gid(&first_line_runs(&in_scripts("(", depth)), "(");
    assert_ne!(
      script_paren, text_level_paren,
      "STIX の ( は段ごとに ssty の字形を持つ（テストの前提）: 深さ {depth}"
    );
    for ((command, open, close), (bare_open, bare_close)) in FENCES.into_iter().zip(BARE_FENCES) {
      let fenced = first_line_runs(&in_scripts(&format!("\\{command}{{x}}"), depth));
      let bare_left = first_line_runs(&in_scripts(bare_open, depth));
      let bare_right = first_line_runs(&in_scripts(bare_close, depth));

      let (left, right) = fence_pair(&fenced, open, close);
      assert_eq!(
        sole_glyph(left).0,
        sole_gid(&bare_left, open),
        "𝑥 は段の字形で覆えるので、左の括弧は裸の括弧と同じ字形: \\{command} 深さ {depth}"
      );
      assert_eq!(
        sole_glyph(right).0,
        sole_gid(&bare_right, close),
        "𝑥 は段の字形で覆えるので、右の括弧は裸の括弧と同じ字形: \\{command} 深さ {depth}"
      );
    }
  }
}

#[test]
fn tall_fence_in_a_script_still_stretches_to_cover_the_body() {
  let runs = first_line_runs("$y^{\\paren{\\frac{a}{b}}}$\n");
  let script_paren = sole_gid(&first_line_runs(&in_scripts("(", 1)), "(");

  let numerator = run_with_text(&runs, MATH_A);
  let denominator = run_with_text(&runs, MATH_B);
  let body_top = numerator.dy + stix_ink_extent(numerator).0;
  let body_bottom = denominator.dy - stix_ink_extent(denominator).1;
  let (left, right) = fence_pair(&runs, "(", ")");
  assert_ne!(
    left.run.glyphs[0].gid, script_paren,
    "上付きの分数は ( の ssty の字形より高く、size variant か glyph assembly で伸ばすはず"
  );
  for delimiter in [left, right] {
    let (top, bottom) = stix_run_ink(&delimiter.run);
    // size variant は advanceMeasurement で選ぶので、インクはそれより 0.01em 未満だけ短いことがある
    let slack = delimiter.run.font_size * 0.01;
    assert!(delimiter.dy + top + slack >= body_top, "括弧は分子のインクの頂まで届くはず");
    assert!(delimiter.dy + bottom - slack <= body_bottom, "括弧は分母のインクの底まで届くはず");
  }
}

/// `runs` のうちテキストが `text` のグリフ列を、上の行（`dy` の大きい方）から順に返す。
fn runs_top_down<'a>(runs: &'a [LineRun], text: &str) -> Vec<&'a LineRun> {
  let mut found: Vec<&LineRun> = runs.iter().filter(|line_run| return line_run.run.text == text).collect();
  found.sort_by_key(|line_run| return -line_run.dy);
  return found;
}

#[test]
fn trailing_explicit_space_in_an_aligned_cell_changes_the_cell_width() {
  for (left, mu_count) in [
    ("a\\negthinspace", -3),
    ("{a\\negthinspace}", -3),
    ("a\\quad", 18),
  ] {
    let (runs, _) = display_parts(&format!("\\begin{{align}}\na &= b \\\\\n{left} &= b\n\\end{{align}}\n"));

    let letters = runs_top_down(&runs, MATH_A);
    let [first_a, second_a] = letters.as_slice() else {
      panic!("𝑎 は 2 行に 1 つずつのはず: {left}");
    };
    let relations = runs_top_down(&runs, "=");
    let [first_eq, second_eq] = relations.as_slice() else {
      panic!("= は 2 行に 1 つずつのはず: {left}");
    };
    // 明示アキの量はセルの段（display 段 = 本文の大きさ）の mu（1mu = font_size/18）
    let space = (first_a.run.font_size * mu_count) / 18.0f64;
    assert_eq!(
      second_eq.dx - second_a.dx,
      first_eq.dx - first_a.dx + space,
      "左のセルの末尾の明示アキの分だけ 𝑎 と = の間が変わる: {left}"
    );
  }
}

#[test]
fn trailing_negative_space_narrows_a_cases_column() {
  let gap = |left: &str| {
    let (runs, _) = display_parts(&format!("\\begin{{cases}}\n{left} & b\n\\end{{cases}}\n"));
    let a = run_with_text(&runs, MATH_A);
    return (run_with_text(&runs, MATH_B).dx - a.dx, a.run.font_size);
  };

  let (plain, font_size) = gap("a");
  let (narrowed, _) = gap("a\\negthinspace");

  // cases の列は左寄せなので、1 列目が縮んだ分だけ 2 列目が左へ寄る
  assert_eq!(narrowed, plain + (font_size * -3) / 18.0f64, "1 列目の末尾の負の明示アキの分だけ列が縮む");
}

#[test]
fn cell_of_only_a_negative_space_does_not_move_the_other_cells() {
  let (runs, _) = display_parts("\\begin{align}\na &= b \\\\\n\\negthinspace &= b\n\\end{align}\n");

  let relations = runs_top_down(&runs, "=");
  let [first_eq, second_eq] = relations.as_slice() else {
    panic!("= は 2 行に 1 つずつのはず");
  };

  assert_eq!(second_eq.dx, first_eq.dx, "幅が負のセルでも列幅は 0 未満にならず、ほかの列は動かない");
}

#[test]
fn trailing_negative_space_in_an_inline_superscript_pulls_the_next_atom_back() {
  let next_and_script = |script: &str| {
    let runs = first_line_runs(&format!("$x^{{{script}}}b$\n"));
    return (run_with_text(&runs, MATH_B).dx, run_with_text(&runs, MATH_A).run.font_size);
  };

  let (plain, script_size) = next_and_script("a");
  let (narrowed, _) = next_and_script("a\\negthinspace");

  // 上付きの右端が基底より右にあるので、上付きの送り幅の縮みがそのまま後続の位置に出る（量は script 段の mu）
  assert_eq!(narrowed, plain + (script_size * -3) / 18.0f64, "上付きの末尾の負の明示アキの分だけ後続が寄る");
}

#[test]
fn trailing_negative_space_in_a_fence_body_pulls_the_next_atom_back() {
  let next_and_size = |body: &str| {
    let runs = first_line_runs(&format!("$\\paren{{{body}}}b$\n"));
    return (run_with_text(&runs, MATH_B).dx, run_with_text(&runs, MATH_A).run.font_size);
  };

  let (plain, font_size) = next_and_size("a");
  // 閉じ括弧の右端より中身の字の右端が右へ出るまで詰める
  let (narrowed, _) = next_and_size("a\\negthinspace\\negthinspace\\negthinspace");

  assert_eq!(narrowed, plain + (font_size * -9) / 18.0f64, "中身の末尾の負の明示アキの分だけ後続が寄る");
}

/// ページのヘッダーに描く字を、箱の順（左のスロットから）につないで返すテストヘルパ（ヘッダーが無ければ空文字列）
fn header_text(page: &Page) -> String {
  let mut text = String::new();
  for block in &page.header {
    if let PlacedBlock::Line { line, .. } = block {
      for placed in &line.boxes {
        push_text(&placed.hbox.content, &mut text);
      }
    }
  }
  return text;
}

/// 節 Alpha の本文に版面を超える長い脚注を置き、続く節 Beta で文書が終わるソース。長い脚注の残りは文書末尾の後ろへ
/// 繰り越され、本文の無い脚注だけのページになる
const CARRIED_FOOTNOTE_SOURCE: &str = "\\section{Alpha}

本文\\footnote{この脚注の本体は非常に長く、マーカーのある本文行と同じページの脚注領域には収まりきらない。\
収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。繰越の部分には番号マーカーを再表示せず、\
本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。次のページでも収まらない場合は同じ規則を\
再帰的に適用し、繰越の連鎖が二ページ以上にまたがることもある。繰越が残っているページでも、その下の本文領域に入るだけの\
本文は流し込む。繰越があるからといって本文を丸ごと次ページへ追い出してしまうと、本文が一行も無いページが並んでしまい\
読み物として破綻するためである。したがって繰越の連鎖が続く間も、各ページには本文が流れ続けることになる。脚注の側から\
見ると、ページごとに脚注領域へ入るだけの行を置き、残りをまた次のページへ送る、という動作を繰越が尽きるまで繰り返して\
いる。この繰り返しは脚注の行数が必ず減っていくので必ず停止する。この脚注の本体は非常に長く、マーカーのある本文行と\
同じページの脚注領域には収まりきらない。収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。\
繰越の部分には番号マーカーを再表示せず、本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。\
この脚注の本体は非常に長く、マーカーのある本文行と同じページの脚注領域には収まりきらない。\
収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。繰越の部分には番号マーカーを再表示せず、\
本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。次のページでも収まらない場合は同じ規則を\
再帰的に適用し、繰越の連鎖が二ページ以上にまたがることもある。繰越が残っているページでも、その下の本文領域に入るだけの\
本文は流し込む。繰越があるからといって本文を丸ごと次ページへ追い出してしまうと、本文が一行も無いページが並んでしまい\
読み物として破綻するためである。したがって繰越の連鎖が続く間も、各ページには本文が流れ続けることになる。脚注の側から\
見ると、ページごとに脚注領域へ入るだけの行を置き、残りをまた次のページへ送る、という動作を繰越が尽きるまで繰り返して\
いる。この繰り返しは脚注の行数が必ず減っていくので必ず停止する。この脚注の本体は非常に長く、マーカーのある本文行と\
同じページの脚注領域には収まりきらない。収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。\
繰越の部分には番号マーカーを再表示せず、本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。\
この脚注の本体は非常に長く、マーカーのある本文行と同じページの脚注領域には収まりきらない。\
収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。繰越の部分には番号マーカーを再表示せず、\
本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。次のページでも収まらない場合は同じ規則を\
再帰的に適用し、繰越の連鎖が二ページ以上にまたがることもある。繰越が残っているページでも、その下の本文領域に入るだけの\
本文は流し込む。繰越があるからといって本文を丸ごと次ページへ追い出してしまうと、本文が一行も無いページが並んでしまい\
読み物として破綻するためである。したがって繰越の連鎖が続く間も、各ページには本文が流れ続けることになる。脚注の側から\
見ると、ページごとに脚注領域へ入るだけの行を置き、残りをまた次のページへ送る、という動作を繰越が尽きるまで繰り返して\
いる。この繰り返しは脚注の行数が必ず減っていくので必ず停止する。この脚注の本体は非常に長く、マーカーのある本文行と\
同じページの脚注領域には収まりきらない。収まらなかった残りの行は、次のページの脚注領域の先頭へ繰り越されて組まれる。\
繰越の部分には番号マーカーを再表示せず、本文の続きとしてそのまま組む。繰越先のページでも本文との区切り罫線は描く。}。

\\section{Beta}

短い本文。
";

/// [`CARRIED_FOOTNOTE_SOURCE`] を `footnote_split` の版面で、ヘッダー中央に「章|節」を置いて組んだページ列
fn carried_footnote_pages(numbering: &'static str) -> Vec<Page> {
  return TestProject::builder()
    .golden_fixture("footnote_split")
    .source_text(CARRIED_FOOTNOTE_SOURCE)
    .style_toml(move |table| {
      test_support::set(table, "header", "center", "{chapter}|{section}");
      test_support::set(table, "footnote", "numbering", numbering);
    })
    .build()
    .laid_out()
    .pages;
}

/// 本文が無く繰越脚注だけのページのヘッダーの字を返す
fn footnote_only_headers(pages: &[Page]) -> Vec<String> {
  return pages
    .iter()
    .filter(|page| return page.blocks.is_empty() && !page.footnotes.is_empty())
    .map(header_text)
    .collect();
}

#[test]
fn footnote_only_page_uses_the_call_section() {
  let headers = footnote_only_headers(&carried_footnote_pages("continuous"));

  assert!(!headers.is_empty(), "脚注だけのページがあるはず");
  assert!(headers.iter().all(|header| return header == "|Alpha"), "呼出元の節を出すはず: {headers:?}");
}

#[test]
fn footnote_only_page_with_per_page_numbering_uses_the_call_section() {
  let headers = footnote_only_headers(&carried_footnote_pages("per_page"));

  assert!(!headers.is_empty(), "脚注だけのページがあるはず");
  assert!(headers.iter().all(|header| return header == "|Alpha"), "呼出元の節を出すはず: {headers:?}");
}

/// ヘッダー中央に「章|節」を置く style 差分
fn chapter_section_header(table: &mut toml::value::Table) {
  test_support::set(table, "header", "center", "{chapter}|{section}");
}

/// 本文 `source` をヘッダー中央に「章|節」を置いて組み、ページごとのヘッダーの字を返す。題目の空白は語間 glue に
/// なって字に現れないので、題目は空白を含まない字面にする
fn running_headers_of(source: &str, style: impl Fn(&mut toml::value::Table) + 'static) -> Vec<String> {
  let pages = TestProject::builder()
    .source_text(source)
    .style_toml(chapter_section_header)
    .style_toml(style)
    .build()
    .laid_out()
    .pages;
  return pages.iter().map(header_text).collect();
}

/// 章・節・小節・部の見出しをページ先頭とページ途中に置いたソース（`\\pagebreak` でページを固定する）
const RUNNING_HEADS_SOURCE: &str = "\\chapter{Alpha}

\\section{One}

a

\\pagebreak

b

\\section{Two}

c

\\pagebreak

d

\\subsection{Deep}

e

\\chapter{Beta}

f

\\part{Gamma}

\\section{Three}

g
";

#[test]
fn running_heads_follow_the_first_block_of_each_page() {
  let headers = running_headers_of(RUNNING_HEADS_SOURCE, |_| {});

  assert_eq!(headers, vec!["Alpha|", "Alpha|One", "Alpha|Two", "Beta|", "|", "|Three"]);
}

#[test]
fn running_heads_before_any_heading_are_empty() {
  let headers = running_headers_of("a\n\n\\pagebreak\n\n\\section{One}\n\nb\n", |_| {});

  assert_eq!(headers, vec!["|", "|One"]);
}

#[test]
fn section_format_without_number_still_updates_the_heads() {
  let headers = running_headers_of(RUNNING_HEADS_SOURCE, |table| {
    test_support::set_heading(table, "section", "format", "{title}");
  });

  assert_eq!(headers, vec!["Alpha|", "Alpha|One", "Alpha|Two", "Beta|", "|", "|Three"]);
}

#[test]
fn heading_moved_by_keep_with_next_shows_on_the_next_page() {
  // keep_with_next_prevents_heading_orphan_end_to_end と同じ版面。題目の空白は字に現れない
  let pages = TestProject::builder()
    .sources(&["tests/text/keepwithnext.sei"])
    .config_toml(|table| test_support::set(table, "pdf", "height", "45mm"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_top", "10mm");
      test_support::set(table, "page", "margin_bottom", "10mm");
      test_support::set(table, "header", "center", "{section}");
    })
    .build()
    .laid_out()
    .pages;

  let moved = pages
    .iter()
    .position(|page| return !page.opening_headings.is_empty())
    .expect("見出しで始まるページがあるはず");
  assert!(moved > 0, "見出しが次のページへ送られているはず");
  let title = header_text(&pages[moved]);
  assert!(["AlphaHeading", "BetaHeading"].contains(&title.as_str()), "送られた見出しを出すはず: {title}");
  assert_ne!(header_text(&pages[moved - 1]), title, "送られる前のページには出ないはず");
}

#[test]
fn index_pages_have_no_heads() {
  let pages = TestProject::builder()
    .golden_fixture("index")
    .style_toml(chapter_section_header)
    .build()
    .laid_out()
    .pages;

  let index_pages: Vec<&Page> = pages.iter().filter(|page| return is_index_page(page)).collect();
  assert!(!index_pages.is_empty(), "索引のページがあるはず");
  assert!(index_pages.iter().all(|page| return header_text(page) == "|"), "索引のページは本文外");
  let last_body = pages.iter().rfind(|page| return !is_index_page(page)).expect("本文のページがあるはず");
  assert_ne!(header_text(last_body), "|", "本文の最終ページは節を出すはず");
}

#[test]
fn bibliography_pages_have_no_heads() {
  let pages = TestProject::builder()
    .golden_fixture("cite")
    .source_text("\\section{One}\n\n本文\\cite{kwan2014}。\n\n\\pagebreak\n")
    .style_toml(chapter_section_header)
    .build()
    .laid_out()
    .pages;
  let headers: Vec<String> = pages.iter().map(header_text).collect();

  assert_eq!(headers.len(), 2, "本文 1 ページと書誌 1 ページのはず: {headers:?}");
  assert_eq!(headers, vec!["|One", "|"]);
}

#[test]
fn front_matter_pages_have_no_heads() {
  let pages = TestProject::builder()
    .golden_fixture("toc")
    .style_toml(chapter_section_header)
    .build()
    .laid_out()
    .pages;

  assert!(
    pages[0]
      .links
      .iter()
      .any(|link| return matches!(link.target, LinkTarget::Internal(AnchorId::Heading(_)))),
    "先頭は目次のページのはず"
  );
  assert_eq!(header_text(&pages[0]), "|");
}

#[test]
fn blank_slot_with_absent_heading_draws_nothing() {
  let pages = TestProject::builder()
    .source_text("本文だけの文書。\n")
    .style_toml(|table| {
      test_support::set(table, "header", "left", "{chapter} ");
      test_support::set(table, "header", "rule_thickness", "0.4pt");
    })
    .build()
    .laid_out()
    .pages;

  assert!(pages.iter().all(|page| return page.header.is_empty()), "行も区切り線も出さないはず");
}

#[test]
fn empty_body_with_running_content_compiles() {
  // 本文ブロックの無い文書でも改ページは 1 ページを返し、柱はそのページに組む
  for center in ["{page}", "{chapter}|{section}"] {
    let pages = TestProject::builder()
      .source_text("// コメントだけ\n")
      .style_toml(move |table| test_support::set(table, "header", "center", center))
      .build()
      .laid_out()
      .pages;

    assert_eq!(pages.len(), 1, "{center}");
  }
}

#[test]
fn continued_table_keeps_the_section_it_started_in() {
  let rows: String = (0..200).map(|row| return format!("\\row{{r{row}}}\n")).collect();
  let source =
    format!("\\section{{One}}\n\na\n\n\\section{{Two}}\n\n\\begin{{table}}[columns=left]\n{rows}\\end{{table}}\n");

  let headers = running_headers_of(&source, |_| {});

  assert!(headers.len() >= 2, "表がページをまたぐはず: {headers:?}");
  assert_eq!(headers[0], "|One", "ページ途中の節はそのページを切り替えない");
  assert!(headers[1..].iter().all(|header| return header == "|Two"), "表の続きは節 Two に属する: {headers:?}");
}

#[test]
fn second_column_heading_does_not_switch_the_page() {
  let filler = |count: usize| return "a\n\n".repeat(count);
  let source = format!("\\section{{One}}\n\n{}\\section{{Two}}\n\n{}", filler(50), filler(10));
  let pages = TestProject::builder()
    .source_text(&source)
    .style_toml(chapter_section_header)
    .style_toml(|table| test_support::set(table, "columns", "count", 2))
    .build()
    .laid_out()
    .pages;

  assert!(
    pages[0].anchors.iter().any(|anchor| return anchor.id == AnchorId::Heading(HeadingKey::new(1))),
    "節 Two は 1 ページ目の 2 段目にあるはず"
  );
  assert_eq!(header_text(&pages[0]), "|One", "段ごとに柱を切り替えない");
}

/// 本文幅 108pt（12pt の仮名 9 字）・左右余白 20pt で、`[text].hanging_punctuation` を `hanging` にした本文 `source` の組版
fn hanging_project(source: &str, hanging: bool) -> TestProjectBuilder {
  return TestProject::builder()
    .source_text(source)
    .config_toml(|table| test_support::set(table, "pdf", "width", "148pt"))
    .style_toml(move |table| {
      test_support::set(table, "page", "margin_left", "20pt");
      test_support::set(table, "page", "margin_right", "20pt");
      test_support::set(table, "text", "hanging_punctuation", hanging);
    });
}

/// 最初のページの本文の行（`PlacedBlock::Line`）を出現順に返す
fn body_lines(project: &TestProject) -> Vec<Line> {
  return project
    .laid_out()
    .pages
    .swap_remove(0)
    .blocks
    .into_iter()
    .filter_map(|block| match block {
      PlacedBlock::Line { line, .. } => return Some(line),
      _ => return None,
    })
    .collect();
}

/// 行のグリフ列を出現順に返す
fn line_runs(line: &Line) -> Vec<LineRun> {
  let mut runs = Vec::new();
  for placed in &line.boxes {
    collect_line_runs(&placed.hbox.content, placed.hbox.width, placed.dx, placed.dy, &mut runs);
  }
  return runs;
}

/// 行の最後のグリフ列
fn last_run(line: &Line) -> LineRun {
  return line_runs(line).pop().expect("行にグリフ列が 1 つはあるはず");
}

/// どの行もぶら下げず、本文幅 108pt に収まっているか
fn nothing_hangs(lines: &[Line]) -> bool {
  return lines.iter().all(|line| {
    return line.hanging == Length::ZERO && line.width().expect("値域内") <= Length::pt(108.0);
  });
}

#[test]
fn hanging_punctuation_hangs_a_comma_that_alone_overflows() {
  for mark in ["、", "。", "，", "．"] {
    let lines = body_lines(&hanging_project(&format!("あいうえおかきくけ{mark}こさし\n"), true).build());

    assert_eq!(lines[0].hanging, Length::pt(6.0), "{mark}");
    assert_close(last_run(&lines[0]).dx, Length::pt(108.0), mark);
    assert_close(lines[0].width_without_hanging().expect("値域内"), Length::pt(108.0), mark);
  }
}

#[test]
fn hanging_punctuation_is_off_by_default() {
  let lines = body_lines(&hanging_project("あいうえおかきくけ、こさし\n", false).build());

  assert!(nothing_hangs(&lines));
}

#[test]
fn hanging_punctuation_leaves_non_target_marks_inside() {
  for mark in [",", ".", "」", "・", "！", "？", "。」", "、、"] {
    let lines = body_lines(&hanging_project(&format!("あいうえおかきくけ{mark}こさし\n"), true).build());

    assert!(nothing_hangs(&lines), "{mark}");
  }
}

#[test]
fn hanging_last_line_is_not_stretched() {
  // 本文幅 110pt: 句読点をぶら下げて 1 行に収め、最終行なので字間を伸ばさず句読点は自然幅の位置に置く
  let lines = body_lines(
    &hanging_project("あいうえおかきくけ。\n", true)
      .config_toml(|table| test_support::set(table, "pdf", "width", "150pt"))
      .build(),
  );

  let runs = line_runs(&lines[0]);
  let (last, body) = runs.split_last().expect("行にグリフ列があるはず");

  assert_eq!(lines.len(), 1);
  assert_eq!(lines[0].hanging, Length::pt(6.0));
  assert_close(last.dx, body.iter().map(|run| return run.width).sum(), "句読点の位置");
}

#[test]
fn hanging_punctuation_needs_room_outside_the_column() {
  // (用紙幅, 右余白, 段数, 段間, ぶら下げるか)。用紙幅は左余白 20pt + 108pt × 段数 + 段間 + 右余白で、本文幅はどの組も 108pt / 段
  for (width, margin_right, columns, gap, hangs) in [
    ("131pt", "3pt", 1, "0pt", false),
    ("260pt", "20pt", 2, "4pt", false),
    ("268pt", "20pt", 2, "12pt", true),
  ] {
    let lines = body_lines(
      &hanging_project("あいうえおかきくけ、こさし\n", true)
        .config_toml(move |table| test_support::set(table, "pdf", "width", width))
        .style_toml(move |table| {
          test_support::set(table, "page", "margin_right", margin_right);
          test_support::set(table, "columns", "count", columns);
          test_support::set(table, "columns", "gap", gap);
        })
        .build(),
    );

    let expected = if hangs { Length::pt(6.0) } else { Length::ZERO };
    assert_eq!(lines[0].hanging, expected, "右余白 {margin_right}・{columns} 段・段間 {gap}");
    assert!(lines[1..].iter().all(|line| return line.hanging == Length::ZERO));
  }
}

#[test]
fn hanging_punctuation_uses_the_right_indent_of_a_quote() {
  // 右余白 0pt・[quote].indent = 12pt: 本文段落はぶら下げず、引用の段落（利用幅 84pt = 7 字）は右字下げの中へぶら下げる
  let lines = body_lines(
    &hanging_project("あいうえおかきくけ、こさし\n\n\\begin{quote}\nあいうえおかき、くけこ\n\\end{quote}\n", true)
      .config_toml(|table| test_support::set(table, "pdf", "width", "128pt"))
      .style_toml(|table| {
        test_support::set(table, "page", "margin_right", "0pt");
        test_support::set(table, "quote", "indent", "12pt");
      })
      .build(),
  );
  let (body, quote) = lines.split_at(2);

  assert!(body.iter().all(|line| return line.hanging == Length::ZERO), "本文段落はぶら下げないはず");
  assert_eq!(quote[0].hanging, Length::pt(6.0));
  assert_close(last_run(&quote[0]).dx, Length::pt(96.0), "引用の句読点の位置");
}

#[test]
fn hanging_punctuation_skips_left_aligned_and_heading_lines() {
  let left = body_lines(
    &hanging_project("あいうえおかきくけ、こさし\n", true)
      .style_toml(|table| test_support::set(table, "text", "alignment", "left"))
      .build(),
  );
  let flushleft =
    body_lines(&hanging_project("\\begin{flushleft}\nあいうえおかきくけ、こさし\n\\end{flushleft}\n", true).build());
  let heading = body_lines(&hanging_project("\\section{あいうえおかきくけ、こさし}\n", true).build());

  for (name, lines) in [
    ("left", left),
    ("flushleft", flushleft),
    ("section", heading),
  ] {
    assert!(lines.iter().all(|line| return line.hanging == Length::ZERO), "{name}");
  }
}

#[test]
fn hanging_comma_keeps_the_link_rect_on_its_glyph() {
  let lines = body_lines(&hanging_project("\\href{https://example.com}{あいうえおかきくけ、}こさし\n", true).build());

  assert_eq!(lines[0].hanging, Length::pt(6.0));
  assert_close(lines[0].links[0].x1, Length::pt(114.0), "リンク矩形の右端");
}

#[test]
fn hanging_comma_across_a_style_boundary_hangs_the_same() {
  let plain = body_lines(&hanging_project("あいうえおかきくけ、こさし\n", true).build());
  let bold = body_lines(&hanging_project("あいうえおかきく\\bold{け、}こさし\n", true).build());

  assert_eq!(plain[0].hanging, Length::pt(6.0));
  assert_eq!(bold[0].hanging, plain[0].hanging);
  assert_close(last_run(&bold[0]).dx, last_run(&plain[0]).dx, "句読点の位置");
}

#[test]
fn hanging_punctuation_keeps_the_text_and_its_clusters() {
  let source = "あいうえおかきくけ\u{3099}、\u{FE00}こさし\n";
  let texts = |lines: &[Line]| {
    return lines.iter().flat_map(line_runs).map(|run| return run.run.text).collect::<Vec<_>>();
  };

  let hung_lines = body_lines(&hanging_project(source, true).build());
  let hung = texts(&hung_lines);
  let plain = texts(&body_lines(&hanging_project(source, false).build()));

  assert_eq!(hung_lines[0].hanging, Length::pt(6.0), "異体字セレクタ付きの句読点もぶら下げるはず");
  assert_eq!(hung.concat(), plain.concat());
  for text in hung.iter().chain(&plain) {
    assert!(!text.starts_with(['\u{3099}', '\u{FE00}']), "結合文字・異体字セレクタで始まる run: {text:?}");
  }
}

#[test]
fn hanging_comma_raises_no_overflow_warning() {
  let compile = |source: &str| {
    return hanging_project(source, true)
      .build()
      .compile()
      .unwrap_or_else(|failure| panic!("compile は成功するはず: {:?}", failure.into_report()));
  };

  let hung = compile("あいうえおかきくけ、こさし\n");
  let long_word = compile("Pneumonoultramicroscopicsilicovolcanoconiosis\n");

  assert!(hung.warnings.is_empty(), "{:?}", hung.warnings);
  let hung_lines = body_lines(&hanging_project("あいうえおかきくけ、こさし\n", true).build());
  assert_eq!(hung_lines[0].hanging, Length::pt(6.0));
  let overflows = long_word
    .warnings
    .iter()
    .filter(|warning| return warning.code().is_some_and(|code| return code.to_string() == "typeset::overflow::line"))
    .count();
  assert_eq!(overflows, 1, "{:?}", long_word.warnings);
}

/// 本文幅 105pt（12pt の仮名 8.75 字）の両端揃えの版面（左右余白 20pt・用紙幅 145pt）
fn narrow_project(source: &str) -> TestProjectBuilder {
  return TestProject::builder()
    .source_text(source)
    .config_toml(|table| test_support::set(table, "pdf", "width", "145pt"))
    .style_toml(|table| {
      test_support::set(table, "page", "margin_left", "20pt");
      test_support::set(table, "page", "margin_right", "20pt");
    });
}

/// 行のグリフ列の（左端, 送り幅）を出現順に返す
fn run_spans(line: &Line) -> Vec<(Length, Length)> {
  return line_runs(line).iter().map(|run| return (run.dx, run.width)).collect();
}

#[test]
fn full_stop_aki_survives_while_comma_aki_absorbs_the_overflow() {
  // 1 行目「あいう。えお、かき」は自然幅 108pt で 3pt 溢れ、読点後のアキだけが 6pt → 3pt に縮む（句点後は 6pt のまま）
  let lines = body_lines(&narrow_project("あいう。えお、かきくけこさしすせそ\n").build());
  let starts: Vec<Length> = line_runs(&lines[0]).iter().map(|run| return run.dx).collect();

  // え・、・か の左端
  for expected in [48.0, 72.0, 81.0] {
    assert!(
      starts.iter().any(|dx| return (*dx - Length::pt(expected)).to_pt().abs() < 0.01),
      "{expected}: {starts:?}"
    );
  }
  let last = last_run(&lines[0]);
  assert_close(last.dx + last.width, Length::pt(105.0), "1 行目の右端");
}

#[test]
fn adjustment_is_the_same_across_bold_color_and_link_boundaries() {
  let plain = body_lines(&narrow_project("あいう。えお、かきくけこさしすせそ\n").build());

  for source in [
    "あいう。えお\\bold{、か}きくけこさしすせそ\n",
    "あいう。\\color[color=#cc0000]{えお、か}きくけこさしすせそ\n",
    "あいう。\\href{https://example.com}{えお、}かきくけこさしすせそ\n",
  ] {
    let lines = body_lines(&narrow_project(source).build());

    assert_eq!(lines.len(), plain.len(), "{source}");
    let (actual, expected) = (run_spans(&lines[0]), run_spans(&plain[0]));
    assert_eq!(actual.len(), expected.len(), "{source}");
    for ((dx, width), (plain_dx, plain_width)) in actual.into_iter().zip(expected) {
      assert_close(dx, plain_dx, source);
      assert_close(width, plain_width, source);
    }
  }
}

#[test]
fn link_rect_follows_the_prioritized_adjustment() {
  let lines = body_lines(&narrow_project("あいう。\\href{https://example.com}{えお、}かきくけこさしすせそ\n").build());

  assert_close(lines[0].links[0].x0, Length::pt(48.0), "リンク矩形の左端（句点後のアキの後ろ）");
  assert_close(lines[0].links[0].x1, Length::pt(78.0), "リンク矩形の右端（読点の右端）");
}

#[test]
fn line_starting_with_an_open_bracket_has_no_leading_aki() {
  // 1 行目「あいう、えおかきく」は自然幅 108pt を読点後のアキで 3pt 詰めて右端 105pt。「 の前のアキは分割点として
  // 行から除かれ、1 行目の末尾にも 2 行目の先頭にも残らない
  let lines = body_lines(&narrow_project("あいう、えおかきく「けこ」\n").build());

  let last = last_run(&lines[0]);
  assert_close(last.dx + last.width, Length::pt(105.0), "1 行目の右端");
  assert_eq!(lines[1].boxes[0].dx, Length::ZERO, "2 行目の始め括弧は行頭に接する");
}

/// 本文幅 108pt（12pt の仮名 9 字）・左右余白 20pt で、行頭の始め括弧の 2 キーを `paragraph_start` / `line_start` にした
/// 本文 `source` の組版
fn bracket_project(source: &str, paragraph_start: &'static str, line_start: &'static str) -> TestProjectBuilder {
  return TestProject::builder()
    .source_text(source)
    .config_toml(|table| test_support::set(table, "pdf", "width", "148pt"))
    .style_toml(move |table| {
      test_support::set(table, "page", "margin_left", "20pt");
      test_support::set(table, "page", "margin_right", "20pt");
      test_support::set(table, "text", "open_bracket_paragraph_start", paragraph_start);
      test_support::set(table, "text", "open_bracket_line_start", line_start);
    });
}

/// 行の最初のグリフ列の水平位置（行頭の箱が字下げのカーンでもグリフで比べる）
fn first_glyph_dx(line: &Line) -> Length { return line_runs(line)[0].dx; }

#[test]
fn open_bracket_at_line_start_is_flush_by_default() {
  let lines = body_lines(&bracket_project("「あい」\n", "none", "none").build());
  let wrapped = body_lines(&bracket_project("あいうえおかきくけ「こさ」\n", "none", "none").build());

  assert_eq!(first_glyph_dx(&lines[0]), Length::ZERO);
  assert_eq!(first_glyph_dx(&wrapped[1]), Length::ZERO);
}

#[test]
fn paragraph_start_half_adds_half_em_after_the_indent() {
  for (indent, expected) in [("0pt", 6.0), ("12pt", 18.0)] {
    let project = bracket_project("「あい」\n", "half", "none")
      .style_toml(move |table| test_support::set(table, "text", "first_line_indent", indent))
      .build();

    assert_close(first_glyph_dx(&body_lines(&project)[0]), Length::pt(expected), indent);
  }
  let noindent = bracket_project("\\noindent「あい」\n", "half", "none")
    .style_toml(|table| test_support::set(table, "text", "first_line_indent", "12pt"))
    .build();
  assert_close(first_glyph_dx(&body_lines(&noindent)[0]), Length::pt(6.0), "noindent");
}

#[test]
fn paragraph_start_half_does_not_move_lines_that_start_with_a_letter() {
  let project = bracket_project("あいう\n", "half", "half")
    .style_toml(|table| test_support::set(table, "text", "first_line_indent", "12pt"))
    .build();

  assert_close(first_glyph_dx(&body_lines(&project)[0]), Length::pt(12.0), "通常文字の行頭は字下げだけ");
}

#[test]
fn line_start_key_covers_wrapped_and_forced_line_starts() {
  let wrapped = body_lines(&bracket_project("あいうえおかきくけ「こさ」\n", "none", "half").build());
  let forced = body_lines(&bracket_project("あいう\\\\「えお」\n", "none", "half").build());
  let para_only = body_lines(&bracket_project("あいうえおかきくけ「こさ」\n", "half", "none").build());

  assert_close(first_glyph_dx(&wrapped[1]), Length::pt(6.0), "折返し後");
  assert_close(first_glyph_dx(&forced[1]), Length::pt(6.0), "明示改行後");
  assert_close(first_glyph_dx(&para_only[1]), Length::ZERO, "段落先頭のキーは折返しに効かない");
}

#[test]
fn line_start_lead_uses_the_bracket_font_size() {
  let project = bracket_project("「あい」\n", "half", "half")
    .style_toml(|table| test_support::set(table, "text", "font_size", "10pt"))
    .build();

  assert_close(first_glyph_dx(&body_lines(&project)[0]), Length::pt(5.0), "10pt の二分");
}

#[test]
fn justified_lines_with_a_lead_still_fill_the_width() {
  // 1 行目は 9 字で埋まり、2 行目は前アキ 6 + 「 6 + 8 字 = 108pt で埋まる（3 行目は 8 字 + 」の最終行）
  let lines =
    body_lines(&bracket_project("あいうえおかきくけ「こさしすせそたちつてとなにぬねの」\n", "none", "half").build());

  assert!(lines.len() >= 3, "複数行に折り返すはず");
  assert_close(first_glyph_dx(&lines[1]), Length::pt(6.0), "2 行目の行頭の始め括弧");
  for line in &lines[..lines.len() - 1] {
    let last = last_run(line);
    assert_close(last.dx + last.width, Length::pt(108.0), "選択と配置が一致して右端がそろう");
  }
}

#[test]
fn bracket_after_a_wrapped_ideographic_space_gets_only_the_line_start_lead() {
  let lines = body_lines(&bracket_project("あいうえおかきくけ　「こさ」\n", "none", "half").build());

  assert_close(first_glyph_dx(&lines[1]), Length::pt(6.0), "全角空白は消え、二分だけ残る");
}

#[test]
fn left_aligned_wrap_applies_the_line_start_lead() {
  let project = bracket_project("あいうえおかきくけ「こさ」\n", "none", "half")
    .style_toml(|table| test_support::set(table, "text", "alignment", "left"))
    .build();
  let lines = body_lines(&project);

  assert_close(first_glyph_dx(&lines[1]), Length::pt(6.0), "貪欲法");
  assert!(lines.iter().all(|line| return line.width().expect("値域内") <= Length::pt(108.0)));
}

#[test]
fn line_start_bracket_inside_a_link_keeps_the_lead_and_the_rect() {
  let lines =
    body_lines(&bracket_project("あいうえおかきくけ\\href{https://example.com}{「こさ」}\n", "none", "half").build());

  assert_close(first_glyph_dx(&lines[1]), Length::pt(6.0), "リンクの中の行頭の始め括弧");
  assert_close(lines[1].links[0].x0, Length::pt(6.0), "リンク矩形は括弧の左端から始まる");
}

#[test]
fn heading_brackets_ignore_the_line_start_keys() {
  let first_line = |key: &'static str| {
    let laid_out = bracket_project("\\section{「題」}\n", key, key).build().laid_out();
    let line = laid_out.pages[0]
      .blocks
      .iter()
      .find_map(|block| match block {
        PlacedBlock::Line { line, .. } => return Some(line.clone()),
        _ => return None,
      })
      .expect("見出しの行があるはず");
    return line_runs(&line).iter().find(|run| return run.run.text.contains('「')).map(|run| return run.dx);
  };

  assert_eq!(first_line("half"), first_line("none"));
}
