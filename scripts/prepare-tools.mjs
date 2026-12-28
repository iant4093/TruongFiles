// Downloads are build inputs. The installed app never fetches an executable.
// Keep versions and SHA-256 values in this file, not in the ignored cache.
import { hash, stageTool } from './tool-stage.mjs';
import { minimumMacOS, verifyMacTool } from './macos-tools.mjs';
import { spawnSync } from 'node:child_process';
import {
  readFileSync,
  existsSync,
  writeFileSync,
  mkdirSync,
  copyFileSync,
  renameSync,
  rmSync,
  mkdtempSync,
} from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const target = join(root, 'target', 'sidecars');
const bin = join(root, 'src-tauri', 'binaries');
const win = process.platform === 'win32';
const platform = process.platform + '-' + process.arch;
// Git Bash puts GNU tar first. Windows bsdtar reads ZIP and 7z files and
// treats drive-qualified paths as local files.
const tar = win ? join(process.env.SystemRoot, 'System32', 'tar.exe') : 'tar';
const suffix = win ? '.exe' : '';
if (process.platform === 'darwin') process.env.MACOSX_DEPLOYMENT_TARGET = minimumMacOS;
mkdirSync(target, { recursive: true });
mkdirSync(bin, { recursive: true });
function run(command, args, cwd = target, read = false, env = process.env) {
  const r = spawnSync(command, args, {
    cwd,
    env,
    windowsHide: true,
    encoding: 'utf8',
    stdio: read ? 'pipe' : 'inherit',
  });
  if (r.error || r.status !== 0)
    throw r.error ?? new Error(`${command} returned ${r.status} ${r.stderr ?? ''}`);
  return r.stdout;
}
function download(url, expected, name = url.split('/').at(-1)) {
  const file = join(target, name);
  if (existsSync(file) && hash(file) === expected) return file;
  const part = `${file}.${process.pid}.part`;
  try {
    run(win ? 'curl.exe' : 'curl', [
      '-fsSL',
      '--proto',
      '=https',
      '--proto-redir',
      '=https',
      '--retry',
      '3',
      '--max-time',
      '900',
      '-o',
      part,
      url,
    ]);
    if (hash(part) !== expected) throw new Error(`Unexpected SHA-256 for ${url}`);
    renameSync(part, file);
    return file;
  } finally {
    rmSync(part, { force: true });
  }
}

const outputs = {
  '7zz': win ? ['7zz.exe', '7z.dll', 'License.txt'] : ['7zz', 'License.txt'],
  rclone: ['rclone' + suffix, 'License.txt'],
  fonts: ['NotoSans-Regular.ttf', 'NotoSans-Bold.ttf', 'License.txt'],
  ffmpeg: win
    ? ['ffmpeg.exe', 'ffprobe.exe', 'License.txt', 'Build.txt']
    : ['ffmpeg', 'ffprobe', 'License.txt', 'Lame-LICENSE.txt', 'Lame-COPYING.txt'],
};

function stage(name, version, prepare) {
  const programs =
    process.platform === 'darwin' && name !== 'fonts'
      ? name === 'ffmpeg'
        ? ['ffmpeg', 'ffprobe']
        : [name]
      : [];
  const changed = stageTool(
    {
      platform,
      target,
      bin,
      name,
      version,
      expected: outputs[name],
      executables: [name + suffix, 'ffprobe' + suffix],
    },
    (dir) => {
      const files = prepare(dir);
      for (const program of programs) verifyMacTool(files[program], process.arch);
      return files;
    },
  );
  if (!changed)
    for (const program of programs) verifyMacTool(join(bin, name, program), process.arch);
  console.log(changed ? `Staged ${name} ${version}` : `${name} ${version} verified`);
}

function seven() {
  const artifacts = {
    'win32-x64': [
      '7z2606-x64.exe',
      '9b697f65ecc2d9b0152f5ee96d72dde522a7827690349d9307935dacf40f42ec',
    ],
    'win32-arm64': [
      '7z2606-arm64.exe',
      '036a00d478ef81f4b4b85fb37b0f934d558341f3f51aa7d36d2a26454740e625',
    ],
    'darwin-x64': [
      '7z2606-mac-x64.tar.xz',
      '3af68b124052da7fc2a246c96b0bea6a68bfee389baa788f4cead1a133445586',
    ],
    'darwin-arm64': [
      '7z2606-mac.tar.xz',
      'b6f17920b4240940461dac8ef4009891881ac44d2a5ead625ede2ec8472185dd',
    ],
  };
  stage('7zz', '26.06', (dir) => {
    const [archive, digest] = artifacts[platform];
    const src = download('https://github.com/ip7z/7zip/releases/download/26.06/' + archive, digest);
    if (win) {
      // Read the embedded archive as data. Never run an installer.
      const bytes = readFileSync(src);
      const offset = bytes.indexOf(Buffer.from('377abcaf271c0004', 'hex'));
      if (offset < 0) throw new Error('Missing 7-Zip payload');
      const payload = join(dir, 'files.7z');
      writeFileSync(payload, bytes.subarray(offset));
      run(tar, ['-xf', payload, '7z.exe', '7z.dll', 'License.txt'], dir);
      return {
        '7zz.exe': join(dir, '7z.exe'),
        '7z.dll': join(dir, '7z.dll'),
        'License.txt': join(dir, 'License.txt'),
      };
    }
    run(tar, ['-xf', src], dir);
    return { '7zz': join(dir, '7zz'), 'License.txt': join(dir, 'License.txt') };
  });
}

// The official v1.76.1 Mac archives target macOS 26. Build the same source
// with the Go linker for Ventura. Mount and self-update aren't used by rcd.
function macRclone(dir, version) {
  const toolchain = {
    x64: ['amd64', '830cfc7aa9cac957f03908131bee2a0e0e5d5b22f1596e2b5dcdd8740e1ee597'],
    arm64: ['arm64', 'fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0'],
  };
  const [arch, digest] = toolchain[process.arch];
  const go = download(`https://go.dev/dl/go1.27.5.darwin-${arch}.tar.gz`, digest);
  const archive = download(
    `https://downloads.rclone.org/${version}/rclone-${version}.tar.gz`,
    '94a46df7e1d2ba67c0d7f55e00906f70da14010a449507df8c6b85d59a6fb6f2',
  );
  run(tar, ['-xzf', go], dir);
  run(tar, ['-xzf', archive], dir);
  const source = join(dir, 'rclone-' + version);
  const output = join(dir, 'rclone');
  const goroot = join(dir, 'go');
  run(
    join(goroot, 'bin', 'go'),
    [
      'build',
      '-p',
      '3',
      '-mod=readonly',
      '-buildvcs=false',
      '-trimpath',
      '-tags',
      'noselfupdate',
      '-ldflags',
      `-s -w -X github.com/rclone/rclone/fs.Version=${version}`,
      '-o',
      output,
      '.',
    ],
    source,
    false,
    {
      ...process.env,
      GOENV: 'off',
      GOTOOLCHAIN: 'local',
      GOROOT: goroot,
      GOOS: 'darwin',
      GOARCH: arch,
      CGO_ENABLED: '0',
      GOFLAGS: '',
      GOPATH: join(target, 'go-path'),
      GOMODCACHE: join(target, 'go-modules'),
      GOCACHE: join(target, 'go-build'),
    },
  );
  return { rclone: output, 'License.txt': join(source, 'COPYING') };
}

function rclone() {
  const artifacts = {
    'win32-x64': [
      'windows-amd64',
      'dd427474e0cdb8bf1461c742340c893f153ec7bede92e5c1c80659248ec1dfa8',
    ],
    'win32-arm64': [
      'windows-arm64',
      '66b5f01604aa913284689a6b0c1111523c4d8317d47650232cf995a9fe50f805',
    ],
  };
  const version = 'v1.76.1';
  if (process.platform === 'darwin') {
    stage('rclone', version + '-go1.27.5-macos' + minimumMacOS, (dir) => macRclone(dir, version));
    return;
  }
  stage('rclone', version, (dir) => {
    const [arch, digest] = artifacts[platform];
    const folder = `rclone-${version}-${arch}`;
    const archive = download(
      `https://github.com/rclone/rclone/releases/download/${version}/${folder}.zip`,
      digest,
    );
    const license = download(
      `https://raw.githubusercontent.com/rclone/rclone/${version}/COPYING`,
      '8cd2e9e750b90a04b7d82dbbca3930c696ae0309d7c10464f90a44f45754cd04',
      'rclone-LICENSE.txt',
    );
    const tool = 'rclone' + suffix;
    run(tar, ['-xf', archive, folder + '/' + tool], dir);
    return { [tool]: join(dir, folder, tool), 'License.txt': license };
  });
}

function fonts() {
  const revision = 'ffebf8c1ee449e544955a7e813c54f9b73848eac';
  const src = `https://raw.githubusercontent.com/notofonts/noto-fonts/${revision}/`;
  stage('fonts', revision, () => ({
    'NotoSans-Regular.ttf': download(
      src + 'hinted/ttf/NotoSans/NotoSans-Regular.ttf',
      'b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5',
    ),
    'NotoSans-Bold.ttf': download(
      src + 'hinted/ttf/NotoSans/NotoSans-Bold.ttf',
      'c976e4b1b99edc88775377fcc21692ca4bfa46b6d6ca6522bfda505b28ff9d6a',
    ),
    'License.txt': download(
      src + 'LICENSE',
      '0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb',
      'Noto-LICENSE.txt',
    ),
  }));
}

function ffmpeg() {
  const version = '9.1';
  const edition = version + '-lame4.1' + (win ? '' : '-macos' + minimumMacOS);
  stage('ffmpeg', edition, (dir) => {
    if (win) {
      const folder = `ffmpeg-${version}-essentials_build`;
      const archive = download(
        `https://github.com/GyanD/codexffmpeg/releases/download/${version}/${folder}.zip`,
        'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd',
      );
      run(
        tar,
        [
          '-xf',
          archive,
          ...['bin/ffmpeg.exe', 'bin/ffprobe.exe', 'LICENSE', 'README.txt'].map(
            (file) => folder + '/' + file,
          ),
        ],
        dir,
      );
      return {
        'ffmpeg.exe': join(dir, folder, 'bin', 'ffmpeg.exe'),
        'ffprobe.exe': join(dir, folder, 'bin', 'ffprobe.exe'),
        'License.txt': join(dir, folder, 'LICENSE'),
        'Build.txt': join(dir, folder, 'README.txt'),
      };
    }
    if (process.platform !== 'darwin') throw new Error('TruongFiles packages Windows and macOS.');
    const archive = download(
      `https://ffmpeg.org/releases/ffmpeg-${version}.tar.xz`,
      '1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433',
    );
    const lame = download(
      'https://downloads.sourceforge.net/project/lame/lame/4.1/lame-4.1.tar.gz',
      '9e429838b6f7d222c1c8b13aba22adf51a3dbb5e85ef835a1a9dc3d17967bb11',
    );
    // Use a scratch directory without spaces for the two configure scripts.
    const work = mkdtempSync('/tmp/truongfiles-media-');
    try {
      run(tar, ['-xf', archive], work);
      run(tar, ['-xf', lame], work);
      const src = join(work, 'ffmpeg-' + version);
      const lib = join(work, 'lame-4.1');
      const prefix = join(work, 'static');
      run(
        'env',
        [
          'ac_cv_prog_cc_c23=no',
          'CFLAGS=-O2 -Wno-implicit-function-declaration',
          './configure',
          '--disable-dependency-tracking',
          '--disable-debug',
          '--disable-shared',
          '--disable-decoder',
          '--disable-frontend',
          '--enable-static',
          '--prefix=' + prefix,
        ],
        lib,
      );
      run('make', ['-j3', 'install'], lib);
      const opts = [
        '--disable-debug',
        '--disable-doc',
        '--disable-ffplay',
        '--disable-shared',
        '--disable-autodetect',
        '--enable-static',
        '--enable-pthreads',
        '--enable-videotoolbox',
        '--enable-audiotoolbox',
        '--enable-zlib',
        '--enable-libmp3lame',
        '--extra-cflags=-I' + join(prefix, 'include'),
        '--extra-ldflags=-L' + join(prefix, 'lib'),
        '--cc=clang',
      ];
      if (process.arch === 'x64') opts.push('--disable-x86asm');
      run('./configure', opts, src);
      run('make', ['-j3', 'ffmpeg', 'ffprobe'], src);
      const files = {
        ffmpeg: join(src, 'ffmpeg'),
        ffprobe: join(src, 'ffprobe'),
        'License.txt': join(src, 'COPYING.LGPLv2.1'),
        'Lame-LICENSE.txt': join(lib, 'LICENSE'),
        'Lame-COPYING.txt': join(lib, 'COPYING'),
      };
      return Object.fromEntries(
        Object.entries(files).map(([name, path]) => {
          const to = join(dir, name);
          copyFileSync(path, to);
          return [name, to];
        }),
      );
    } finally {
      if (dirname(work) === '/tmp' && work.startsWith('/tmp/truongfiles-media-'))
        rmSync(work, { recursive: true, force: true });
    }
  });
}

const all = { seven, rclone, fonts, ffmpeg };
const selection = process.argv.slice(2);
for (const key of selection.length ? selection : Object.keys(all)) {
  if (!Object.hasOwn(all, key)) throw new Error(`Unknown build tool ${key}`);
  all[key]();
}
