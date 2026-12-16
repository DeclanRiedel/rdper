#!/usr/bin/env python3
"""Disposable xrdp -> private Xvnc desktop. Must run inside a new network namespace."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument('--test', required=True, type=Path)
parser.add_argument('--host-netns', required=True, type=int)
args = parser.parse_args()
assert Path('/proc/self/ns/net').stat().st_ino != args.host_netns, 'Private network namespace required'
subprocess.run(['ip', 'link', 'set', 'lo', 'up'], check=True)
assert subprocess.check_output(['ip', '-j', 'route']).strip() == b'[]', 'External routes forbidden'

def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]

with tempfile.TemporaryDirectory(prefix='rdper-xrdp-') as temporary:
    root = Path(temporary)
    env = {key: value for key, value in os.environ.items() if key in ['PATH', 'LD_LIBRARY_PATH', 'SSL_CERT_FILE']}
    env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / 'config'), XDG_RUNTIME_DIR=str(root / 'runtime'))
    (root / 'runtime').mkdir(mode=0o700)
    password = root / 'vnc-pass'
    tool = shutil.which('tigervncpasswd') or shutil.which('vncpasswd')
    password.write_bytes(subprocess.check_output([tool, '-f'], input=b'rdper123\n', env=env))
    password.chmod(0o600)
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', str(root / 'key.pem'), '-out', str(root / 'cert.pem'), '-days', '1', '-subj', '/CN=localhost'], env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    der = subprocess.check_output(['openssl', 'x509', '-in', str(root / 'cert.pem'), '-outform', 'DER'], env=env)
    fingerprint = ':'.join(f'{byte:02X}' for byte in hashlib.sha256(der).digest())
    vnc_port, rdp_port = port(), port()
    candidates = list(Path('/usr/lib').glob('**/xrdp/libvnc.so'))
    if os.environ.get('RDPER_XRDP_LIB'): candidates.insert(0, Path(os.environ['RDPER_XRDP_LIB']))
    assert candidates, 'xrdp libvnc backend required'
    config = root / 'xrdp.ini'
    config.write_text(f'''[Globals]
ini_version=1
fork=false
port=tcp://127.0.0.1:{rdp_port}
security_layer=tls
crypt_level=high
certificate={root / 'cert.pem'}
key_file={root / 'key.pem'}
ssl_protocols=TLSv1.2, TLSv1.3
autorun=rdper-test
max_bpp=32
use_fastpath=both
runtime_user=root
runtime_group=root
[Logging]
LogFile={root / 'xrdp.log'}
LogLevel=WARNING
EnableSyslog=false
[rdper-test]
name=rdper-test
lib={candidates[0]}
username=na
password=ask
ip=127.0.0.1
port={vnc_port}
''')
    test_config = root / 'lab.json'
    test_config.write_text(json.dumps(dict(address=f'127.0.0.1:{rdp_port}', username='rdper-test', password='rdper123', security='Tls', fingerprint=fingerprint)))
    test_config.chmod(0o600)
    env['RDPER_INTEROP_CONFIG'] = str(test_config)
    processes = []
    read_fd, write_fd = os.pipe()
    try:
        vnc = shutil.which('Xtigervnc') or shutil.which('Xvnc')
        processes.append(subprocess.Popen([vnc, '-displayfd', str(write_fd), '-geometry', '640x480', '-depth', '24', '-rfbport', str(vnc_port), '-localhost', '-SecurityTypes', 'VncAuth', '-PasswordFile', str(password), '-nolisten', 'tcp'], env=env, pass_fds=(write_fd,), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        os.close(write_fd)
        with os.fdopen(read_fd) as display_fd:
            display = display_fd.readline().strip()
        assert display.isdigit() and processes[0].poll() is None, 'Private Xvnc failed'
        subprocess.run(['xsetroot', '-display', ':' + display, '-solid', '#234455'], env=env, check=True)
        xrdp = shutil.which('xrdp') or '/usr/sbin/xrdp'
        processes.append(subprocess.Popen([xrdp, '--nodaemon', '--config', str(config)], env=env, cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        for _ in range(100):
            assert processes[-1].poll() is None, (root / 'xrdp.log').read_text() if (root / 'xrdp.log').exists() else 'xrdp exited'
            try:
                with socket.create_connection(('127.0.0.1', rdp_port), timeout=0.1): break
            except OSError: time.sleep(0.05)
        subprocess.run([str(args.test.resolve()), 'session::interop::real_server_interoperability', '--ignored', '--exact'], env=env, check=True, timeout=75)
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                process.terminate()
                try: process.wait(timeout=5)
                except subprocess.TimeoutExpired: process.kill(); process.wait()
