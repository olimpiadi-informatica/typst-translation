import { APIRequestContext, expect } from '@playwright/test';
import { TEST_CREDENTIALS } from './server';
import { buildTaskZip, TaskZipOptions } from './zip';

export interface ImportUserRow {
  username: string;
  languages: string[];
  contestants: Array<{
    name: string;
    code: string;
    online_bit?: boolean;
  }>;
}

export interface UserOverview {
  user: {
    id: number;
    username: string;
    password: string;
    login_epoch: number;
    automatic_translation_budget: number;
  };
  languages: Array<{
    id: number;
    code: string;
    user_id: number;
    public: boolean;
  }>;
  contestants: Array<{
    id: number;
    code: string;
    name: string;
    online_bit: boolean;
    user_id: number;
    language_id: number | null;
    language_decided: boolean;
  }>;
  contest_statuses: Array<{
    id: number;
    user_id: number;
    contest_id: number;
    finalized_translations: boolean;
    finalized_at: string | null;
  }>;
}

export interface AdminUserOverviewResponse {
  users: UserOverview[];
  contests: Array<{ id: number; name: string }>;
}

export interface AllResponse {
  contests: Array<{
    contest: { id: number; name: string };
    tasks: Array<{
      id: number;
      contest_id: number;
      name: string;
      translations: Array<{
        id: number;
        task_id: number;
        language_id: number;
        content_hash: string | null;
        session_token: string | null;
      }>;
    }>;
    user_statuses: Array<{
      id: number;
      user_id: number;
      contest_id: number;
      finalized_translations: boolean;
      finalized_at: string | null;
    }>;
  }>;
  languages: Array<{
    id: number;
    code: string;
    user_id: number;
    public: boolean;
  }>;
  users: Array<{
    id: number;
    username: string;
    password: string;
  }>;
  contestants: Array<{
    id: number;
    code: string;
    name: string;
    user_id: number;
    language_id: number | null;
    language_decided: boolean;
  }>;
  printed_contestants: Array<[number, number]>;
}

export class ApiClient {
  constructor(private readonly req: APIRequestContext) {}

  private async postOk<T = void>(url: string, data?: unknown): Promise<T> {
    const res = await this.req.post(url, {
      headers: { 'content-type': 'application/json' },
      data: data === undefined ? 'null' : JSON.stringify(data),
    });
    expect(
      res.ok(),
      `POST ${url} failed (${res.status()}): ${await res.text()}`,
    ).toBe(true);
    const text = await res.text();
    return (text ? JSON.parse(text) : undefined) as T;
  }

  private async getOk<T>(url: string): Promise<T> {
    const res = await this.req.get(url);
    expect(
      res.ok(),
      `GET ${url} failed (${res.status()}): ${await res.text()}`,
    ).toBe(true);
    return (await res.json()) as T;
  }

  async loginAdmin(password: string = TEST_CREDENTIALS.adminPassword) {
    await this.postOk('/api/admin/login', password);
  }

  async loginStaff(password: string = TEST_CREDENTIALS.staffPassword) {
    await this.postOk('/api/staff/login', password);
  }

  async loginUser(username: string, password: string) {
    await this.postOk('/api/login', { username, password });
  }

  async logout() {
    await this.postOk('/api/logout');
  }

  async impersonate(userId: number) {
    await this.postOk('/api/admin/users/impersonate', { user_id: userId });
  }

  async createContest(name: string) {
    await this.postOk('/api/admin/create_contest', { name });
  }

  async importUsers(rows: ImportUserRow[]) {
    const jsonl_content = rows.map((r) => JSON.stringify(r)).join('\n');
    await this.postOk('/api/admin/users/import', { jsonl_content });
  }

  async updatePasswords(rows: Array<{ username: string; password: string }>) {
    const jsonl_content = rows.map((r) => JSON.stringify(r)).join('\n');
    await this.postOk('/api/admin/users/update_passwords', { jsonl_content });
  }

  async importTaskZip(contestId: number, zip: Buffer, update = false) {
    await this.postOk('/api/tasks/import', {
      contest_id: contestId,
      update,
      zip_file: Array.from(zip),
    });
  }

  async importTask(
    contestId: number,
    taskName: string,
    options: TaskZipOptions = {},
    update = false,
  ) {
    const zip = buildTaskZip(taskName, options);
    await this.importTaskZip(contestId, zip, update);
  }

  async addUserLanguage(userId: number, languageCode: string) {
    await this.postOk('/api/admin/users/add_language', {
      user_id: userId,
      language_code: languageCode,
    });
  }

  async setUserBudget(userId: number, nanodollars: number) {
    await this.postOk('/api/admin/users/set_budget', {
      user_id: userId,
      new_budget: nanodollars,
    });
  }

  async toggleContestFinalization(
    userId: number,
    contestId: number,
    finalized: boolean,
  ) {
    await this.postOk('/api/admin/users/toggle_contest_finalization', {
      user_id: userId,
      contest_id: contestId,
      finalized,
    });
  }

  async getUsersOverview(): Promise<AdminUserOverviewResponse> {
    return this.getOk('/api/admin/users/overview');
  }

  async getAll(): Promise<AllResponse> {
    return this.getOk('/api/all');
  }

  async getStatementVersions(
    taskId: number,
  ): Promise<Array<{ id: number; task_id: number; created_at: string }>> {
    return this.getOk(`/api/tasks/${taskId}/statement_versions/all`);
  }

  async assignLanguage(contestantId: number, languageId: number | null) {
    await this.postOk('/api/user/assign_language_to_contestant', {
      contestant_id: contestantId,
      language_id: languageId,
    });
  }

  async toggleLanguagePublic(languageId: number, isPublic: boolean) {
    await this.postOk('/api/user/toggle_language_public_status', {
      language_id: languageId,
      public: isPublic,
    });
  }

  async saveTranslation(
    taskId: number,
    languageId: number,
    content: string,
    sessionToken = 'seed-session-token',
  ) {
    await this.postOk('/api/user/set_translation_session_token', {
      task_id: taskId,
      language_id: languageId,
      session_token: sessionToken,
    });
    await this.postOk('/api/update_translation', {
      task_id: taskId,
      language_id: languageId,
      content: Array.from(Buffer.from(content, 'utf8')),
      session_token: sessionToken,
    });
  }

  async finalizeContest(contestId: number) {
    await this.postOk('/api/user/finalize_translation', contestId);
  }
}

export interface BasicSeed {
  contestId: number;
  taskId: number;
  taskName: string;
  alice: {
    id: number;
    username: string;
    password: string;
    langId: number;
    langCode: string;
    contestantId: number;
  };
  bob: {
    id: number;
    username: string;
    password: string;
    langId: number;
    langCode: string;
    contestantId: number;
  };
}

/**
 * Seeds a standard contest ("Day 1") with one offline Typst task ("alpha")
 * and two delegations ("alice" with IT, "bob" with FR) with known passwords.
 */
export async function seedBasicContest(
  api: ApiClient,
  taskOptions: TaskZipOptions = { includePng: true },
): Promise<BasicSeed> {
  await api.loginAdmin();
  await api.createContest('Day 1');
  await api.importUsers([
    {
      username: 'alice',
      languages: ['IT'],
      contestants: [{ name: 'Alice One', code: 'ITA-1', online_bit: false }],
    },
    {
      username: 'bob',
      languages: ['FR'],
      contestants: [{ name: 'Bob One', code: 'FRA-1', online_bit: false }],
    },
  ]);
  await api.updatePasswords([
    { username: 'alice', password: 'alice-password' },
    { username: 'bob', password: 'bob-password' },
  ]);

  const overview = await api.getUsersOverview();
  const contest = overview.contests.find((c) => c.name === 'Day 1');
  if (!contest) {
    throw new Error('Seeded contest not found');
  }

  await api.importTask(contest.id, 'alpha', taskOptions);
  const all = await api.getAll();
  const task = all.contests
    .find((c) => c.contest.id === contest.id)
    ?.tasks.find((t) => t.name === 'alpha');
  if (!task) {
    throw new Error('Seeded task not found');
  }

  const alice = overview.users.find((u) => u.user.username === 'alice')!;
  const bob = overview.users.find((u) => u.user.username === 'bob')!;

  return {
    contestId: contest.id,
    taskId: task.id,
    taskName: task.name,
    alice: {
      id: alice.user.id,
      username: 'alice',
      password: 'alice-password',
      langId: alice.languages[0].id,
      langCode: alice.languages[0].code,
      contestantId: alice.contestants[0].id,
    },
    bob: {
      id: bob.user.id,
      username: 'bob',
      password: 'bob-password',
      langId: bob.languages[0].id,
      langCode: bob.languages[0].code,
      contestantId: bob.contestants[0].id,
    },
  };
}
