import { ChildProcess, execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

let cachedTlsCert: { key: string; cert: string } | null = null;

function getSelfSignedCert(): { key: string; cert: string } {
  if (cachedTlsCert) {
    return cachedTlsCert;
  }
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'typst-e2e-cert-'));
  const keyPath = path.join(tmpDir, 'key.pem');
  const certPath = path.join(tmpDir, 'cert.pem');
  try {
    execFileSync(
      'openssl',
      [
        'req',
        '-x509',
        '-newkey',
        'rsa:2048',
        '-keyout',
        keyPath,
        '-out',
        certPath,
        '-days',
        '1',
        '-nodes',
        '-subj',
        '/CN=127.0.0.1',
        '-addext',
        'subjectAltName=IP:127.0.0.1,DNS:localhost',
      ],
      { stdio: 'ignore' },
    );
    cachedTlsCert = {
      key: fs.readFileSync(keyPath, 'utf8'),
      cert: fs.readFileSync(certPath, 'utf8'),
    };
    return cachedTlsCert;
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

async function startHttpsProxy(
  targetPort: number,
): Promise<{ server: https.Server; port: number }> {
  const { key, cert } = getSelfSignedCert();
  const proxy = https.createServer({ key, cert }, (req, res) => {
    const proxyReq = http.request(
      {
        hostname: '127.0.0.1',
        port: targetPort,
        path: req.url,
        method: req.method,
        headers: req.headers,
      },
      (proxyRes) => {
        res.writeHead(proxyRes.statusCode ?? 502, proxyRes.headers);
        proxyRes.pipe(res);
      },
    );
    proxyReq.on('error', () => {
      if (!res.headersSent) {
        res.writeHead(502);
      }
      res.end();
    });
    req.pipe(proxyReq);
  });

  await new Promise<void>((resolve, reject) => {
    proxy.once('error', reject);
    proxy.listen(0, '127.0.0.1', () => resolve());
  });
  const addr = proxy.address();
  if (!addr || typeof addr === 'string') {
    proxy.close();
    throw new Error('Failed to bind local HTTPS proxy');
  }
  return { server: proxy, port: addr.port };
}

const HELPERS_DIR = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HELPERS_DIR, '../..');

export const TEST_CREDENTIALS = {
  adminPassword: 'e2e-admin-password',
  staffPassword: 'e2e-staff-password',
  jwtSigningKey: 'e2e-test-jwt-signing-key-0123456789abcdef',
  geminiApiKey: 'e2e-fake-gemini-key',
} as const;

function resolveBackendBin(): string {
  const candidates = [
    process.env.E2E_BACKEND_BIN,
    path.join(REPO_ROOT, 'backend/target/debug/backend'),
    path.join(REPO_ROOT, 'backend/target/release/backend'),
  ].filter((p): p is string => Boolean(p));

  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    `Backend binary not found. Checked: ${candidates.join(', ')}. Build backend or run e2e_tests/run.sh.`,
  );
}

function resolveFrontendDist(): string {
  const candidates = [
    process.env.E2E_FRONTEND_DIST,
    path.join(REPO_ROOT, 'frontend/dist-e2e'),
    path.join(REPO_ROOT, 'frontend/dist'),
  ].filter((p): p is string => Boolean(p));

  for (const candidate of candidates) {
    if (fs.existsSync(path.join(candidate, 'index.html'))) {
      return candidate;
    }
  }
  throw new Error(
    `Frontend dist not found. Checked: ${candidates.join(', ')}. Build frontend or run e2e_tests/run.sh.`,
  );
}

async function allocateFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      if (!addr || typeof addr === 'string') {
        srv.close();
        reject(new Error('Failed to allocate ephemeral port'));
        return;
      }
      const { port } = addr;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

export class BackendServer {
  readonly baseUrl: string;
  readonly backendUrl: string;
  readonly workDir: string;
  private readonly proc: ChildProcess;
  private readonly proxy: https.Server;
  private logs: string[] = [];
  private exited = false;
  private exitCode: number | null = null;
  private spawnError: Error | null = null;

  private constructor(
    baseUrl: string,
    backendUrl: string,
    workDir: string,
    proc: ChildProcess,
    proxy: https.Server,
    logs: string[],
    initialSpawnError: Error | null,
  ) {
    this.baseUrl = baseUrl;
    this.backendUrl = backendUrl;
    this.workDir = workDir;
    this.proc = proc;
    this.proxy = proxy;
    this.logs = logs;
    this.spawnError = initialSpawnError;
    this.exited =
      initialSpawnError !== null ||
      proc.exitCode !== null ||
      proc.signalCode !== null;
    this.exitCode = proc.exitCode;
    this.proc.on('error', (err) => {
      this.spawnError = err;
      this.exited = true;
    });
    this.proc.on('exit', (code) => {
      this.exited = true;
      this.exitCode = code;
    });
  }

  getLogs(): string {
    return this.logs.join('');
  }

  static async start(): Promise<BackendServer> {
    const maxAttempts = 3;
    for (let attempt = 1; ; attempt++) {
      try {
        return await BackendServer.startOnce();
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        if (
          attempt < maxAttempts &&
          (msg.includes('AddrInUse') || msg.includes('Address already in use'))
        ) {
          continue;
        }
        throw err;
      }
    }
  }

  private static async startOnce(): Promise<BackendServer> {
    const backendBin = resolveBackendBin();
    const frontendDist = resolveFrontendDist();
    const port = await allocateFreePort();
    const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'typst-trans-e2e-'));

    fs.symlinkSync(frontendDist, path.join(workDir, 'dist'));

    const configPath = path.join(workDir, 'config.toml');
    const configToml = [
      `jwt_signing_key = "${TEST_CREDENTIALS.jwtSigningKey}"`,
      `admin_password = "${TEST_CREDENTIALS.adminPassword}"`,
      `staff_password = "${TEST_CREDENTIALS.staffPassword}"`,
      `listen_address = "127.0.0.1:${port}"`,
      `gemini_api_key = "${TEST_CREDENTIALS.geminiApiKey}"`,
      '',
    ].join('\n');
    fs.writeFileSync(configPath, configToml, 'utf8');

    const dbPath = path.join(workDir, 'db.sqlite');
    const logs: string[] = [];

    const proc = spawn(backendBin, ['--config-path', configPath], {
      cwd: workDir,
      env: {
        ...process.env,
        DATABASE_URL: `sqlite://${dbPath}?mode=rwc`,
        RUST_LOG: process.env.E2E_BACKEND_LOG || 'warn',
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    let initialSpawnError: Error | null = null;
    proc.once('error', (err) => {
      initialSpawnError = err;
      logs.push(`spawn error: ${err.message}\n`);
    });
    proc.stdout?.on('data', (chunk: Buffer) => logs.push(chunk.toString()));
    proc.stderr?.on('data', (chunk: Buffer) => logs.push(chunk.toString()));

    const backendUrl = `http://127.0.0.1:${port}`;
    let proxy: https.Server;
    let httpsPort: number;
    try {
      ({ server: proxy, port: httpsPort } = await startHttpsProxy(port));
    } catch (err) {
      try {
        proc.kill('SIGKILL');
      } catch {
        // Already exited.
      }
      try {
        fs.rmSync(workDir, { recursive: true, force: true });
      } catch {
        // Ignore cleanup errors.
      }
      throw err;
    }
    const baseUrl = `https://127.0.0.1:${httpsPort}`;
    const server = new BackendServer(
      baseUrl,
      backendUrl,
      workDir,
      proc,
      proxy,
      logs,
      initialSpawnError,
    );

    try {
      await server.waitUntilReady(15_000);
    } catch (err) {
      await server.stop();
      throw err;
    }

    return server;
  }

  private async waitUntilReady(timeoutMs: number): Promise<void> {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (this.exited) {
        const detail = this.spawnError
          ? `spawn error: ${this.spawnError.message}`
          : `exit code ${this.exitCode}`;
        throw new Error(
          `Backend failed to start (${detail}).\nLogs:\n${this.getLogs()}`,
        );
      }
      try {
        const res = await fetch(`${this.backendUrl}/api/whoami`, {
          method: 'POST',
        });
        if (res.ok) {
          return;
        }
      } catch {
        // Server not accepting connections yet.
      }
      await new Promise((r) => setTimeout(r, 40));
    }
    throw new Error(
      `Timed out waiting for backend at ${this.backendUrl}.\nLogs:\n${this.getLogs()}`,
    );
  }

  async stop(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.proxy.close(() => resolve());
      this.proxy.closeAllConnections?.();
    });

    if (
      !this.exited &&
      this.proc.exitCode === null &&
      this.proc.signalCode === null &&
      this.proc.pid
    ) {
      await new Promise<void>((resolve) => {
        const killTimer = setTimeout(() => {
          try {
            this.proc.kill('SIGKILL');
          } catch {
            // Already gone.
          }
        }, 3000);

        this.proc.once('exit', () => {
          clearTimeout(killTimer);
          resolve();
        });

        try {
          this.proc.kill('SIGTERM');
        } catch {
          clearTimeout(killTimer);
          resolve();
        }
      });
    }

    try {
      fs.rmSync(this.workDir, { recursive: true, force: true });
    } catch {
      // Ignore cleanup errors.
    }
  }
}
