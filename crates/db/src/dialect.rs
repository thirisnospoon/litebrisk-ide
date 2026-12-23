//! Words of the three SQL dialects: what completion offers, and which names need quotes.

use crate::Driver;

/// Words that start a statement.
const STATEMENTS: &str = "select insert update delete with create alter drop truncate begin commit rollback explain values savepoint analyze grant revoke";
const PG_STATEMENTS: &str = "copy vacuum merge call do set show listen notify refresh reindex comment lock table";
const MY_STATEMENTS: &str = "replace show describe use set call load optimize lock unlock start";
const SQLITE_STATEMENTS: &str = "replace pragma vacuum attach detach reindex";

/// Words inside statements. Two-word ones are offered whole.
const COMMON: &str = "all|and|as|asc|between|by|cascade|case|cast|check|collate|column|constraint|create|cross join|current_date|current_time|\
current_timestamp|default|delete|desc|distinct|drop|else|end|escape|except|exists|explain|false|foreign key|for|from|full join|group by|having|if exists|if not exists|\
in|index|inner join|insert into|intersect|into|is|is not null|is null|join|key|left join|like|limit|natural|not|not null|null|offset|on|or|order by|outer|over|partition by|\
primary key|recursive|references|rename|right join|row|rows|select|set|table|temporary|then|to|trigger|true|union|union all|unique|update|using|values|view|when|where|window|with";
const PG_WORDS: &str = "analyze|any|array|at time zone|concurrently|conflict|cross join lateral|distinct on|do nothing|do update set|excluded|extension|fetch first|filter|for update|\
function|generated always as identity|grouping sets|ilike|interval|lateral|left join lateral|materialized|nulls first|nulls last|on conflict|only|range|returning|rollup|schema|sequence|\
similar to|skip locked|some|tablesample|type|within group";
const MY_WORDS: &str = "auto_increment|character set|database|div|duplicate key update|engine|for update|force index|ignore|interval|mod|on duplicate key update|regexp|rlike|straight_join|\
unsigned|use index|with rollup|xor";
const SQLITE_WORDS: &str = "autoincrement|abort|conflict|do nothing|do update set|excluded|fail|filter|glob|ignore|indexed by|isnull|match|notnull|nulls first|nulls last|on conflict|\
or ignore|or replace|regexp|replace|returning|rowid|strict|virtual|without rowid";

const TYPES: &str = "bigint boolean char date decimal double float int integer numeric real smallint text time timestamp varchar";
const PG_TYPES: &str = "bigserial bytea cidr citext inet interval json jsonb money regclass serial timestamptz tsquery tsvector uuid xml";
const MY_TYPES: &str = "binary bit blob datetime enum json longblob longtext mediumint mediumtext signed tinyint unsigned varbinary year";
const SQLITE_TYPES: &str = "blob";

const FUNCTIONS: &str = "abs avg ceil coalesce concat count cume_dist dense_rank first_value floor lag last_value lead length lower ltrim max min nth_value ntile nullif percent_rank \
power rank replace round row_number rtrim sign sqrt substr substring sum trim upper";
const PG_FUNCTIONS: &str = "age any_value array_agg array_append array_length array_position array_remove array_to_string bit_and bit_or bool_and bool_or btrim cardinality char_length \
clock_timestamp concat_ws currval date_bin date_part date_trunc decode encode every exp extract format gen_random_uuid generate_series greatest initcap json_agg json_build_array \
json_build_object json_object_agg jsonb_agg jsonb_array_elements jsonb_array_elements_text jsonb_array_length jsonb_build_array jsonb_build_object jsonb_each jsonb_each_text \
jsonb_extract_path_text jsonb_object_agg jsonb_object_keys jsonb_path_query jsonb_pretty jsonb_set jsonb_strip_nulls jsonb_typeof least left ln log lpad make_date make_interval md5 mod \
mode nextval now overlay percentile_cont percentile_disc pg_get_viewdef pg_relation_size pg_size_pretty pg_sleep pg_total_relation_size plainto_tsquery position quote_ident quote_literal \
random regexp_match regexp_matches regexp_replace regexp_split_to_array regexp_split_to_table repeat reverse right row_to_json rpad setval split_part starts_with statement_timestamp \
stddev stddev_pop stddev_samp string_agg string_to_array strpos to_char to_date to_json to_jsonb to_number to_timestamp to_tsquery to_tsvector translate trunc ts_rank unnest \
var_pop var_samp variance websearch_to_tsquery width_bucket";
const MY_FUNCTIONS: &str = "adddate addtime ascii bin bit_and bit_count bit_or bit_xor char_length concat_ws conv convert_tz crc32 curdate curtime date date_add date_format date_sub datediff \
day dayname dayofmonth dayofweek dayofyear elt exp extract field find_in_set format found_rows from_base64 from_days from_unixtime greatest group_concat hex hour if ifnull inet_aton \
inet_ntoa insert instr json_array json_arrayagg json_contains json_extract json_keys json_length json_object json_objectagg json_remove json_replace json_search json_set json_table \
json_type json_unquote json_valid last_day last_insert_id least left ln locate log log10 log2 lpad makedate maketime md5 microsecond minute mod month monthname now period_diff pi \
position quarter quote rand regexp_instr regexp_like regexp_replace regexp_substr repeat reverse right row_count rpad sec_to_time second sha1 sha2 sleep soundex space std stddev \
stddev_pop stddev_samp str_to_date strcmp subdate substring_index subtime sysdate time time_format time_to_sec timediff timestampadd timestampdiff to_base64 to_days truncate unhex \
unix_timestamp utc_date utc_timestamp uuid var_pop var_samp variance week weekday weekofyear year yearweek";
const SQLITE_FUNCTIONS: &str = "changes char date datetime format glob group_concat hex ifnull iif instr json json_array json_array_length json_each json_extract json_group_array \
json_group_object json_insert json_object json_patch json_quote json_remove json_replace json_set json_tree json_type json_valid julianday last_insert_rowid likelihood likely printf \
quote random randomblob soundex sqlite_version strftime string_agg time total total_changes typeof unhex unicode unixepoch unlikely zeroblob";

/// Words that cannot be a bare table or column name (or an alias) in every dialect here.
const RESERVED: &str = "all alter and any as asc between by case check collate column constraint create cross current_date current_time current_timestamp default delete desc distinct drop else \
end except exists false for foreign from full grant group having in index inner insert intersect into is join key left like limit natural not null offset on or order outer over primary \
references returning right row rows select set table then to trigger true union unique update user using values view when where window with";
const PG_RESERVED: &str = "analyse analyze array asymmetric both do end fetch ilike initially isnull lateral leading localtime localtimestamp notnull only placing session_user similar some \
symmetric tablesample trailing variadic verbose";
const MY_RESERVED: &str = "add analyze before bigint binary blob both call change char condition convert database databases dec decimal describe div double dual each explain fetch float force \
fulltext function generated groups if ignore int integer interval iterate keys kill lateral leading leave lines load lock long loop match mod numeric optimize option out partition \
precision procedure purge range rank read real recursive regexp release rename repeat replace require restrict return revoke rlike schema schemas separator show signal smallint sql \
starting straight_join system terminated trailing undo unlock unsigned usage use varchar varying while write xor zerofill";
const SQLITE_RESERVED: &str = "add autoincrement commit deferrable escape glob if isnull nothing notnull transaction";

fn by_dialect(driver: Option<Driver>, pg: &'static str, my: &'static str, sqlite: &'static str) -> &'static str {
    match driver {
        Some(Driver::Postgres) => pg,
        Some(Driver::Mysql) => my,
        Some(Driver::Sqlite) => sqlite,
        // No data source: only what every dialect has.
        None => "",
    }
}

pub fn statements(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    STATEMENTS.split_whitespace().chain(by_dialect(driver, PG_STATEMENTS, MY_STATEMENTS, SQLITE_STATEMENTS).split_whitespace())
}

pub fn words(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    COMMON.split('|').chain(by_dialect(driver, PG_WORDS, MY_WORDS, SQLITE_WORDS).split('|').filter(|w| !w.is_empty()))
}

pub fn types(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    TYPES.split_whitespace().chain(by_dialect(driver, PG_TYPES, MY_TYPES, SQLITE_TYPES).split_whitespace())
}

pub fn functions(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    FUNCTIONS.split_whitespace().chain(by_dialect(driver, PG_FUNCTIONS, MY_FUNCTIONS, SQLITE_FUNCTIONS).split_whitespace())
}

/// `word` (any case) has a meaning of its own in this dialect: it is not a bare name.
pub fn is_reserved(driver: Option<Driver>, word: &str) -> bool {
    RESERVED.split_whitespace().chain(by_dialect(driver, PG_RESERVED, MY_RESERVED, SQLITE_RESERVED).split_whitespace()).any(|w| w.eq_ignore_ascii_case(word))
}

/// `name` means itself when written without quotes. PostgreSQL folds bare names to lower case.
pub fn is_bare_name(driver: Option<Driver>, name: &str) -> bool {
    let folds = matches!(driver, Some(Driver::Postgres));
    let first = name.chars().next();
    first.is_some_and(|c| c == '_' || c.is_alphabetic())
        && name.chars().all(|c| c == '_' || c.is_alphanumeric())
        && !(folds && name.chars().any(char::is_uppercase))
        && !is_reserved(driver, name)
}
