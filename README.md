# GMVault Web

Browse and search a local GMVault backup in your browser. Open a folder directly or import it into a single SQLite file for faster startup. Supports attachment filters, original message downloads, reversible local deletion, and export back to GMVault folders.

[Download the latest release](https://github.com/mkunz7/gmvault-web/releases/latest) and extract the archive for your platform. Prebuilt binaries are unsigned. Back up your mail before making changes.

![GMVault Web showing labels, the demo inbox and a winter market email](screenshot.JPG)

Run `gmvault-web --help` (or `-h`) for commands and examples. Use `--version` to check your installed version. In PowerShell use `.\gmvault-web.exe --help`. On macOS and Linux use `./gmvault-web --help`.

## macOS and Linux

Choose macOS arm64 for Apple Silicon, macOS x64 for Intel, or Linux x64 for 64-bit Intel/AMD Linux. In Terminal, change to the extracted directory and run one of these examples. Replace the example folder with your own backup path.

    ./gmvault-web serve "$HOME/GMVault/db"
    ./gmvault-web import "$HOME/GMVault/db" mail.db
    ./gmvault-web serve mail.db
    ./gmvault-web export mail.db "$HOME/RestoredMail"

Keep the terminal open. If a browser does not launch, open the printed loopback address. Press Ctrl+C to stop the viewer.

## Windows

Double-click **gmvault-web.exe** or **Open Mail.cmd**. Type **D** to browse for a database or **F** to choose a folder, then press Enter. You can also paste a path or drag a file or folder into the console. Press Enter on its own to open an existing mail.db beside the executable.

Keep the console open while reading. Close that window or press Ctrl+C to stop its server. Closing the browser tab alone leaves the server running. Each window serves its own archive at the address it prints.

### PowerShell

Run these in the folder containing gmvault-web.exe. Replace the export path with the folder containing the GMVault year-month directories.

    .\gmvault-web.exe import "D:\GMVault\db" mail.db
    .\gmvault-web.exe serve mail.db

To keep another archive separate, choose another database filename in both commands. You can also drag a database onto the executable. Append --no-open to the serve command to suppress browser launch.

## Try the fictional inbox

From the repository root, use Python 3.9 or newer to generate 24 sample messages with labels and attachments. Choose a new folder so existing mail stays separate.

    python scripts/create_demo.py "Demo Mail"

Open the resulting folder directly in the viewer, or create a standalone database.

    .\gmvault-web.exe import "Demo Mail" demo.db
    .\gmvault-web.exe serve demo.db

On macOS or Linux use `python3` and `./gmvault-web`.

## Import and storage

- Stop the viewer before importing. The importer recursively reads unencrypted .eml.gz or .eml and matching .meta files. Point it at the mail tree only. Files in subdirectories such as quarantine are included too.
- Use one database per account. GMVault numeric filenames identify messages. Rerun the same command after interruption or to add new messages. Existing IDs are skipped, including any later label changes. Transactions commit every 500 new messages. Errors appear in the console. Check totals and keep your source backup.
- The SQLite file holds the gzip originals, metadata, readable text and an FTS5 index. Allow extra disk space for text, index and temporary transaction files. Close the program before copying the database. No external mail folder or database service is required for viewing.
- Search matches all entered words across sender, recipients, subject and text. Labels narrow the results. Messages appear newest first, 50 at a time. HTML is converted to text. Download the original for rich formatting and full headers.
- The database is unencrypted. Protect it like the original mail. The viewer listens on 127.0.0.1 (default port 8787) without authentication. Other users on the same machine may access it while running. Treat downloaded attachments as untrusted.

## Build

Use a current stable Rust toolchain with a C compiler for bundled SQLite. Run `cargo build --release`. The standalone binary in target/release embeds the web interface.

## Render email

Messages open in plain text. Choose **Render email** to see the HTML layout and embedded images in a sandboxed preview. **Show plain text** returns to the original view. Both folder and database mode read the original message on demand, including in existing archives.

**Load external images** lets the browser contact image hosts for this message, which can reveal that you opened it. Use **Settings** beside the search box to choose **Render HTML by default** and **Load external images by default** independently. Both start off. The external image preference applies to automatic previews and manually rendered messages. Saved choices apply across archives and ports for your user account. Refresh other open tabs to pick up changes. Per-message overrides last until you switch messages. Scripts, forms and link navigation are disabled. Some layouts may look different and images on old servers may no longer be available.

## Date range

Expand **Date range** under the search box. **From** and **Through** include the entire selected days in your browser's local time zone. Leave either field blank for an open-ended search or use the same date twice for one day. Dates combine with keywords, labels, Trash and attachment filters. **Clear dates** leaves other filters in place.

## Attachment search

Expand **Attachments** under the search field. Filter by presence, a partial filename or extension, and minimum or maximum file size. Bounds include both endpoints. Sizes use decoded download bytes, with 1 KB = 1,000 bytes and 1 MB = 1,000,000 bytes. A single file must meet all the criteria. The filters combine with text search and labels.

On first opening an older database, the app needs write access once to build the attachment index from stored messages. Writable databases also store local Trash state.

## Export to Outlook PST

Use a database or GMVault folder as the source. Choose a new destination. The [pstsmith](https://docs.rs/pstsmith/latest/pstsmith/) writer runs locally without Outlook.

    .\gmvault-web.exe export-pst mail.db archive.pst
    .\gmvault-web.exe export-pst "D:\GMVault\db" archive.pst

For large archives, use **--split** with a new directory. A single PST has a 10 GB limit. Split mode writes numbered files of up to 10 GB each.

    .\gmvault-web.exe export-pst mail.db "D:\OutlookParts" --split

On macOS and Linux use `./gmvault-web`. The command skips local Trash and exports each GMVault ID once. Gmail system labels determine the Outlook folder, with Archive as the fallback. Custom labels are passed to the converter as categories. The converter reads dates from email headers. Folder and category names, message formatting and metadata can differ from Gmail.

Allow space for decoded mail in your system temporary directory as well as the final PST files. These files contain private mail. Keep the original archive for recovery and verify the result before relying on it. Use the GMVault folder export when you need the original message bytes.

## Export a database to a GMVault folder

    .\gmvault-web.exe export mail.db "D:\RestoredMail"

Use a new destination outside your import tree. The command reads the database without modifying it. It writes one message at a time into YYYY-MM folders based on the stored UTC date. Each folder contains ID.eml.gz files with attachments intact and ID.meta files when metadata was available. JSON formatting may change. Original folder paths and empty folders are not stored.

Rerun the same command to verify and skip identical files after an interruption. A conflicting file stops the export without overwriting it. Keep the database until you verify the output.

## Browse a folder directly

    .\gmvault-web.exe serve "D:\GMVault\db"

Or drag a folder or database onto gmvault-web.exe or Open Mail.cmd. For a folder named data use `.\gmvault-web.exe serve data`. If port 8787 is busy the app opens a different local port and prints the URL.

Folder mode scans subfolders for .eml.gz and .eml files and builds a temporary SQLite search index before opening the browser. No permanent database is created. Allow temporary disk space for decoded message text and search data. Keep the source files in place for downloads. Restart to refresh the index after changes. Use import for faster repeated startup on large archives.


## Delete and restore

Open a message and choose **Delete**. Confirm the move, then use **Undo** or open **Trash** and choose **Restore**. Clear any search filters if a message is hidden. Refresh older browser tabs after an upgrade.

- In folder mode, the viewer moves the message and any matching metadata into a .gmvault-trash directory beside the message. Restore moves them back. The importer skips those directories. Avoid concurrent edits to the same mail tree.
- In database mode, Trash is stored in the database. Exports skip trashed messages. Use a new export destination because export never removes existing files. Importing the same ID again does not restore it.
- Changes affect only the open archive. They do not sync to Gmail, another database, or the original import source. Trash remains recoverable until you empty it.
- Local users and programs with access to the viewer can change the archive. Stop the server when finished.

### Empty Trash

Open Trash and choose **Empty Trash**. Check the total before confirming. This permanently removes all indexed messages in Trash, even those hidden by filters. You cannot undo this action.

Folder mode deletes the trashed email files and their matching metadata. If a file operation fails, earlier deletions may already have completed. Restart the viewer to rescan after an error. Database mode removes messages and related index entries in one transaction. SQLite can reuse freed space without shrinking the database file. This feature does not securely wipe storage, erase backups, or change Gmail. A later import can add messages again if the original files still exist.
