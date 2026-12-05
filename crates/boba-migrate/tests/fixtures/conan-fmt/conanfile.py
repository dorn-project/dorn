from conan import ConanFile
from conan.tools.cmake import CMake, cmake_layout

class FmtConan(ConanFile):
    name = "fmt"

    def layout(self):
        cmake_layout(self)

    def build(self):
        cmake = CMake(self)
        cmake.configure()
