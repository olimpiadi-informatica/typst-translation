DROP TABLE IF EXISTS printed_documents;
DROP TABLE IF EXISTS draft_print_queue;
DROP TABLE IF EXISTS rendered_pdf_cache;
CREATE UNIQUE INDEX idx_tasks_contest_name ON tasks(contest_id, name);
