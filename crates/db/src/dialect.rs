//! Words of the SQL dialects: what completion offers, and which names need quotes.

use crate::{Driver, Quote};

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

const MS_STATEMENTS: &str = "merge exec execute declare set use print if while go backup restore dbcc deny return";
const MS_WORDS: &str = "apply|clustered|cross apply|fetch next|for json auto|for json path|for xml path|identity|include|merge|nolock|nonclustered|offset|option|output|outer apply|percent|pivot|\
rows only|schema|sequence|top|unpivot|with (nolock)|with ties|within group";
const MS_TYPES: &str = "binary bit datetime datetime2 datetimeoffset geography geometry hierarchyid image money nchar ntext nvarchar rowversion smalldatetime smallmoney sql_variant \
sysname tinyint uniqueidentifier varbinary xml";
const MS_FUNCTIONS: &str = "ascii charindex checksum choose convert count_big datalength dateadd datediff datefromparts datename datepart day db_id db_name eomonth error_message format \
getdate getutcdate greatest hashbytes iif isdate isjson isnull json_modify json_query json_value least left len month newid newsequentialid object_id object_name openjson parse \
patindex quotename rand replicate reverse right scope_identity space stdev stdevp str string_agg string_split stuff switchoffset sysdatetime sysdatetimeoffset sysutcdatetime \
todatetimeoffset translate try_cast try_convert try_parse unicode var varp year";
const MS_RESERVED: &str = "add authorization backup begin break browse bulk cascade checkpoint close clustered coalesce commit compute contains containstable continue convert cursor \
database dbcc deallocate declare deny disk distributed double dump errlvl escape exec execute exit external fetch file fillfactor freetext freetexttable function goto holdlock \
identity identity_insert identitycol if kill lineno load merge national nocheck nonclustered nullif of off offsets open opendatasource openquery openrowset openxml option percent \
pivot plan precision print proc procedure public raiserror read readtext reconfigure replication restore restrict return revert revoke rollback rowcount rowguidcol rule save schema \
securityaudit session_user setuser shutdown some statistics system_user tablesample textsize top tran transaction truncate try_convert tsequal unpivot updatetext use varying view \
waitfor while writetext";

const CH_STATEMENTS: &str = "show describe use optimize system kill rename exchange attach detach set check";
const CH_WORDS: &str = "any join|array join|asof join|codec|engine|final|format|global in|ilike|interval|left array join|limit by|materialized|on cluster|order by|partition by|prewhere|\
sample|settings|ttl|with cube|with rollup|with totals";
const CH_TYPES: &str = "AggregateFunction Array Bool Date32 DateTime DateTime64 Decimal128 Decimal32 Decimal64 Enum16 Enum8 FixedString Float32 Float64 IPv4 IPv6 Int128 Int16 Int256 \
Int32 Int64 Int8 JSON LowCardinality Map Nested Nullable SimpleAggregateFunction String Tuple UInt128 UInt16 UInt256 UInt32 UInt64 UInt8 UUID";
const CH_FUNCTIONS: &str = "addDays addHours addMonths any anyLast argMax argMin arrayConcat arrayCount arrayDistinct arrayElement arrayExists arrayFilter arrayJoin arrayMap arraySort \
arraySum avgIf cityHash64 concatWithSeparator corr countIf currentDatabase dateDiff dictGet domain empty extractAll formatDateTime formatReadableSize generateUUIDv4 groupArray \
groupArrayDistinct groupBitAnd groupUniqArray has hasAll hasAny if ifNull indexOf isNull JSONExtract JSONExtractInt JSONExtractString JSONHas lowerUTF8 match maxIf median minIf \
multiIf neighbor notEmpty now now64 numbers position quantile quantileExact quantiles rand replaceAll replaceOne replaceRegexpAll runningDifference splitByChar splitByString \
stddevPop stddevSamp subtractDays sumIf sumMap toDate toDateTime toDateTime64 toDayOfWeek toDecimal64 toFloat64 toHour toInt32 toInt64 toIntervalDay toMonday toMonth \
toStartOfDay toStartOfFiveMinutes toStartOfHour toStartOfInterval toStartOfMinute toStartOfMonth toStartOfWeek toString toTypeName toUInt32 toUInt64 toUnixTimestamp toYear \
toYYYYMM toYYYYMMDD today topK tupleElement uniq uniqCombined uniqExact upperUTF8 varPop varSamp version yesterday";
const CH_RESERVED: &str = "array asof final format global prewhere sample settings anti semi";

const DUCK_STATEMENTS: &str = "copy attach detach describe summarize show pragma install load set reset export import use call checkpoint from pivot unpivot vacuum";
const DUCK_WORDS: &str = "anti join|asof join|at time zone|by name|columns|conflict|distinct on|do nothing|do update set|exclude|filter|group by all|ilike|interval|lateral|list|macro|\
nulls first|nulls last|on conflict|or replace|order by all|positional join|qualify|replace|returning|sample|semi join|sequence|similar to|struct|union by name|using sample";
const DUCK_TYPES: &str = "bit blob enum hugeint interval json list map struct timestamptz tinyint ubigint uinteger union usmallint utinyint uuid";
const DUCK_FUNCTIONS: &str = "age any_value approx_count_distinct approx_quantile arg_max arg_min array_agg bool_and bool_or contains concat_ws current_schema date_add date_diff \
date_part date_trunc day dayname epoch epoch_ms extract first format generate_series getenv greatest hash hour ifnull isfinite json_extract json_extract_string last last_day \
least left len list list_aggregate list_contains list_distinct list_filter list_sort list_transform list_value ln log lpad make_date map median mode month monthname now printf \
quantile_cont quantile_disc random range read_csv read_json read_parquet regexp_extract regexp_full_match regexp_matches regexp_replace repeat reverse right rpad split_part \
starts_with stddev stddev_pop stddev_samp string_agg string_split strftime strptime strpos struct_pack time_bucket to_days to_json to_timestamp today trunc typeof unnest uuid \
var_pop var_samp variance week year";
const DUCK_RESERVED: &str = "analyse analyze array asymmetric both deferrable do end fetch initially lambda lateral leading offset only pivot pivot_longer pivot_wider placing qualify \
returning show some summarize symmetric trailing unpivot variadic";

/// What a dialect adds to the words every one has.
#[derive(Default)]
struct Dialect {
    statements: &'static str,
    words: &'static str,
    types: &'static str,
    functions: &'static str,
    reserved: &'static str,
}

fn dialect(driver: Option<Driver>) -> Dialect {
    let new = |statements, words, types, functions, reserved| Dialect { statements, words, types, functions, reserved };
    match driver {
        Some(Driver::Postgres) => new(PG_STATEMENTS, PG_WORDS, PG_TYPES, PG_FUNCTIONS, PG_RESERVED),
        Some(Driver::Mysql) => new(MY_STATEMENTS, MY_WORDS, MY_TYPES, MY_FUNCTIONS, MY_RESERVED),
        Some(Driver::Sqlite) => new(SQLITE_STATEMENTS, SQLITE_WORDS, SQLITE_TYPES, SQLITE_FUNCTIONS, SQLITE_RESERVED),
        Some(Driver::SqlServer) => new(MS_STATEMENTS, MS_WORDS, MS_TYPES, MS_FUNCTIONS, MS_RESERVED),
        Some(Driver::Clickhouse) => new(CH_STATEMENTS, CH_WORDS, CH_TYPES, CH_FUNCTIONS, CH_RESERVED),
        Some(Driver::DuckDb) => new(DUCK_STATEMENTS, DUCK_WORDS, DUCK_TYPES, DUCK_FUNCTIONS, DUCK_RESERVED),
        // No data source, or an unknown database behind ODBC: only what every dialect has.
        Some(Driver::Odbc(_) | Driver::Redis | Driver::MongoDb) | None => Dialect::default(),
    }
}

pub fn statements(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    STATEMENTS.split_whitespace().chain(dialect(driver).statements.split_whitespace())
}

pub fn words(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    COMMON.split('|').chain(dialect(driver).words.split('|').filter(|w| !w.is_empty()))
}

pub fn types(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    TYPES.split_whitespace().chain(dialect(driver).types.split_whitespace())
}

pub fn functions(driver: Option<Driver>) -> impl Iterator<Item = &'static str> {
    FUNCTIONS.split_whitespace().chain(dialect(driver).functions.split_whitespace())
}

/// `word` (any case) has a meaning of its own in this dialect: it is not a bare name.
pub fn is_reserved(driver: Option<Driver>, word: &str) -> bool {
    RESERVED.split_whitespace().chain(dialect(driver).reserved.split_whitespace()).any(|w| w.eq_ignore_ascii_case(word))
}

/// `name` means itself when written without quotes. PostgreSQL folds bare names to lower case,
/// the databases usually reached through ODBC (Oracle, DB2, Snowflake) to upper case.
pub fn is_bare_name(driver: Option<Driver>, name: &str) -> bool {
    let folds = match driver {
        Some(Driver::Postgres) => name.chars().any(char::is_uppercase),
        Some(Driver::Odbc(Quote::Double)) => name.chars().any(char::is_lowercase),
        _ => false,
    };
    let first = name.chars().next();
    first.is_some_and(|c| c == '_' || c.is_alphabetic())
        && name.chars().all(|c| c == '_' || c.is_alphanumeric())
        && !folds
        && !is_reserved(driver, name)
}
