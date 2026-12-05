from conan import ConanFile
from conan.tools.gnu import Autotools

class ZlibConan(ConanFile):
    name = "zlib"

    def build(self):
        tools = Autotools(self)
        tools.configure()
        tools.make()
