'''Starts a kernel for the editor, without a file for its ports and its key.

The editor passes the key in a variable, and the maximum size of a message in bytes as an argument.
The kernel chooses free ports, and this prints them.
'''

import sys

# The folder of the document can contain files with the names of modules.
if sys.path[:1] == ['']:
    del sys.path[0]

import json
import os
import signal

# The programs that the code starts must not inherit the key.
connection = json.loads(os.environ.pop('TEXT_EDITOR_KERNEL'))

from ipykernel.ipkernel import IPythonKernel
from ipykernel.kernelapp import IPKernelApp
from jupyter_client.session import Session
from traitlets import default

LARGEST = int(sys.argv[1])
PORTS = ['shell_port', 'control_port', 'iopub_port']

if not hasattr(IPythonKernel, 'interrupt_request'):
    sys.exit('The kernel needs ipykernel 6.9 or later')


class Kernel(IPythonKernel):
    async def interrupt_request(self, *arguments):
        # `ipykernel` ignores this message on Windows. The message arrives in a thread of its own, and
        # the signal has no function while no code runs. In contrast to `_thread.interrupt_main`, this
        # also ends `time.sleep`.
        if os.name == 'nt' and callable(signal.getsignal(signal.SIGINT)):
            signal.raise_signal(signal.SIGINT)
        await super().interrupt_request(*arguments)


class SmallSession(Session):
    def serialize(self, msg, ident=None):
        # The editor has not enough memory for each message that Python has.
        parts = super().serialize(msg, ident)
        size = sum(map(len, parts))
        if size <= LARGEST:
            return parts
        if msg['header']['msg_type'].endswith('_reply'):
            # The editor waits for this message, for example after an error with a long text.
            name = msg['content'].get('ename', 'TooLarge')
            text = f'The text has {size:,} bytes'
            content = {'status': 'error', 'ename': name, 'evalue': text, 'traceback': []}
            return super().serialize({**msg, 'content': content}, ident)
        content = {'data': {'application/x-too-large': size}, 'metadata': {}}
        return super().serialize(self.msg('display_data', content, msg['parent_header']), ident)

    def send(self, stream, msg_or_type, *arguments, buffers=None, **more):
        # Only widgets use the buffers, and the editor does not show widgets.
        if isinstance(msg_or_type, dict):
            msg_or_type = {**msg_or_type, 'buffers': []}
        return super().send(stream, msg_or_type, *arguments, **more)


class App(IPKernelApp):
    @default('session')
    def _session_default(self):
        return SmallSession(parent=self)

    def init_connection_file(self):
        self.load_connection_info(connection)

    def write_connection_file(self, **_):
        ports = [getattr(self, port) for port in PORTS]
        print('kernel', *ports, file=sys.__stdout__, flush=True)


# Without its warnings, the last line is the reason for the end of the kernel.
App.launch_instance(argv=[], kernel_class=Kernel, log_level=40)
