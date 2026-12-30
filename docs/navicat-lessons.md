# Lessons from Navicat's release history

Read on 2026-12-26 from <https://www.navicat.com/en/products/navicat-premium-release-note>: Windows 18.0.10 back to 8.2, macOS 18.0.7 back to 8.1, Linux 18.0.3 back to 8.2. The whole page was read, but through extraction rather than a line-by-line inventory. Navicat's text and artwork are not copied here.

The recurring kinds of defects, and where Thoptera stands. Status words are those of [`AGENTS.md`](../AGENTS.md).

| Recurring problem | Thoptera | Evidence |
|---|---|---|
| Import damages values: byte order mark, leading zeros, decimals, blank against `NULL`, quoted line breaks | Automatically tested on PostgreSQL, live verified | `assert_import_keeps_values` |
| Import loses column mapping or types | Automatically tested: columns match by name, types can be edited, the DDL is shown first | same |
| `NULL`, empty text and the word "NULL" are confused | Automatically tested | `staged_text_keeps_null_empty_and_leading_zeros_apart` |
| An edit in a table without a primary key hits other rows | Automatically tested: all columns are matched and the row count is checked. The grid shows a warning icon | `assert_fidelity_and_guarded_saves` |
| Pages overlap when nothing defines the order | With a primary key, pages are ordered by it. **Without one they are not ordered**; the warning icon is the only hint | grid SQL in the footer |
| Structure sync touches generated or identity columns | Automatically tested: an unedited table proposes no change | `assert_structure_round_trips` |
| Composite keys are shown or dropped as several keys; an index behind a constraint cannot be dropped | Automatically tested on PostgreSQL and MariaDB | `assert_keys_can_be_added_and_dropped` |
| A failure inside a batch looks like success | Fixed and automatically tested | `assert_sessions_and_accounts` |
| Passwords are saved although the user said no | Fixed, automatically tested, live verified | `storable_connection` |
| Names with quotes, dots or underscores break filters and drops | Automatically tested for drops, accounts and grid SQL. Not tested for explorer filters | |
| Scheduled backups silently stop | Fixed: see the ledger. The Backup page now says why backups cannot run | `phase3_structure_diff_compare_history_and_completion` |
| Backups omit triggers or foreign keys | DBX's exporter is used. A MariaDB dump with a view, a trigger and a foreign key is restored under another name in the integration test | |
| Focus is lost; Escape or Shift+Tab does the wrong thing | New query tabs and dialogs take focus; Escape is scoped to the cell. Tree, objects and grid are operated with the keyboard only in a scenario | `keyboard::` |
| Memory grows with large results | Results and pages are limited. Sessions of 1,500 steps and a table of a million rows are measured | [`performance.md`](performance.md) |

## Reference values measured in Navicat Premium 18 on macOS

No object or connection name was recorded, and no setting was changed.

| Area | Navicat | Thoptera |
|---|---|---|
| Toolbar | Connection, New Query, Table, View, Function, User, Others, Backup, Query, then tools; labels under colour icons, no separators | Same order; Automation and BI do not exist, Transfer and Monitor take their place |
| Table tab title | `table@database.schema (connection)` | Same |
| Table footer | Add, delete, apply, discard, refresh, warning, SQL, first / previous / page / next / last, grid or form | Same, plus Data, Struct and Index switches |
| Status text | Records in page, last refresh | Same, plus duration |
| New Connection | Type grid with recents and search, then a form with right-aligned labels | Same steps. Tabs differ: Navicat also has Databases, HTTP and Remarks |
| Records per page | 1,000 | 1,000 for new tabs |

## Completion in the query editor, observed in Navicat Premium 18 on macOS

| Situation | Navicat | Thoptera |
|---|---|---|
| When the list opens | After a letter or a dot. Not after a space, in a string or in a comment | Same, with Ctrl+Space, and after the space behind `FROM`, `JOIN`, `ON`, `WHERE` and other words that a name follows. There Enter stays a new line until an arrow key was used |
| What matches | The letters in their order, names that begin with them first, matched letters marked | Same |
| Tab and Enter | Both accept; no space is added | Same. Tab indents when no list is open |
| Escape | Closes the list, the text stays | Same |
| Keywords | Upper case | Same |
| Inside a word | The whole word is the pattern and is replaced | Same |
| After `FROM` | Tables first | Same |
| After `alias.` | The columns of that table, with their types | Same |
| After `schema.` | The objects of that schema | Same |
| In `WHERE` | Columns, then keywords, then functions with their parameters | Same |
| What a suggestion says | Its name and type | Also what a word or function means, with an example, and the key, type, `NULL` and comment of a column |
| After `JOIN` | Tables | Tables that a foreign key links first, with the condition written; a condition guessed from names says so |
| Inside `INSERT INTO table (` | Not observed | The columns, without those that stand there already |

### What DBeaver and DataGrip add, and what was taken from them

Read on 2026-12-30: DBeaver's [completion settings](https://github.com/dbeaver/dbeaver/wiki/SQL-Assist-and-Auto-Complete), its completion source and the names of its tests, and DataGrip's pages on [completion](https://www.jetbrains.com/help/datagrip/auto-completing-code.html) and its [settings](https://www.jetbrains.com/help/datagrip/settings-code-completion.html). Behaviour was compared; no code or text was copied. Navicat stays the reference for how the list looks and which keys it takes.

DBeaver has two engines. The semantic one parses the statement with one general grammar and knows scopes, and its documentation says that it can fail on the syntax of a particular database. The older one goes by the position alone and can be wrong in subqueries. "Combined" runs both. Thoptera has one: it reads words and parentheses, never needs a statement to be complete or known, and knows scopes. So there is nothing to fall back to, and what it cannot read costs suggestions, not all of them. DBeaver's tests name what users reported as broken; the same situations are now in `columns_come_from_what_the_cursor_can_reach`.

| Idea | From | Thoptera |
|---|---|---|
| Scopes of subqueries, `WITH`, `LATERAL` and joins in parentheses | DBeaver | Same. Before 0.1.5 a query in `FROM` or `WITH` was also offered the columns beside it |
| `*` becomes the columns | Both | On request, Ctrl+Space behind the star, and only if every table is known |
| `GROUP BY` gets all that is not aggregated | DataGrip | Same, unless a function is not known to be an aggregate or not |
| The columns of `INSERT` | DataGrip | The list opens at the parenthesis, with all columns that need a value |
| `USING (…)` offers what both sides have, without the table | DBeaver | Same |
| Join by foreign key, and by names where there is none | Both | Same; a guess is called one |
| The same name in several tables is written with its table | Both | Same, with the alias as it was written: `"o"` is not `o` on Tibero |
| An alias is added when a table is completed | Both, as an option | Not taken: it writes what nobody asked for |
| Values of a column are suggested | DBeaver, off by default | Not taken: it would read rows while somebody types |
| Words of the open text are suggested | DBeaver, "Hippie" | Not taken: a word is not a name of the database |
| Tables of all schemas are searched | Both, as an option | Not taken: the schema is suggested, and a dot after it lists its tables |
| The order learns from what was chosen | DataGrip | Not taken: the same letters should always give the same list |

## Daily work

What people do all day in a database client, from the live Navicat app, its [manual](https://www.navicat.com/en/support/online-manual), and DBeaver's pages on the [data editor](https://github.com/dbeaver/dbeaver/wiki/Data-Editor) and its [shortcuts](https://github.com/dbeaver/dbeaver/wiki/Shortcuts). Neither publishes how often something is done, so the order below follows what is lost when it goes wrong, not a statistic.

| Work | What both make sure of | Thoptera |
|---|---|---|
| Look at a table, narrow it down, follow a key | Filter by the value under the pointer; go to the referenced row; nothing is written | `day::an_analyst_follows_a_question` |
| Write, run and correct SQL | The statement under the cursor runs; a failure names its place; the text before a format comes back | `day::a_developer_writes_and_corrects_sql` |
| Correct rows | Enter edits, Escape gives up the cell, a save applies all, a second command discards all; `NULL` and empty text are different commands | `day::a_price_list_is_brought_up_to_date`, `keyboard::from_the_connection_to_a_saved_cell` |
| Work on test and production at once | Each document names its connection and database | `day::two_environments_stay_apart` |
| Go on after an interruption | Text and documents are there again; nothing is run by itself | `day::work_is_interrupted_and_goes_on` |
| Many documents for hours | Tabs open, close and come back in any order | `session::any_order_1` to `4`, `long::hours_in_one_window` |

Both also have commands that Thoptera lacks: duplicating a row, undoing one step in the grid, jumping to the next statement, and turning lines into comments. Nobody asked for them yet.
