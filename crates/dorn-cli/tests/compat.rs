use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

use dorn_core::{Digest, Target};
use sha2::{Digest as _, Sha256};

struct Release {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    sha256: &'static str,
    backend: &'static str,
    options: &'static str,
    recipe: &'static str,
    dependencies: &'static [&'static Release],
}

fn success(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|err| panic!("{command:?}: {err}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn index(registry: &Path, release: &Release) {
    let upstream = success(Command::new("curl").args([
        "-fsSL",
        "--retry",
        "2",
        "--max-time",
        "120",
        release.url,
    ]))
    .stdout;
    assert_eq!(
        format!("{:x}", Sha256::digest(&upstream)),
        release.sha256,
        "{}",
        release.url
    );
    let repack = !release.recipe.is_empty() || release.name == LIBPNG.name;
    let archive = if repack {
        fixture_archive(release, &upstream)
    } else {
        upstream
    };
    let digest = Digest::of(&archive);
    let file = format!("archives/{}.tar.gz", release.name);
    write(&registry.join(&file), archive);
    let mut entry = format!(
        "[[version]]\nversion = {:?}\nchecksum = \"{digest}\"\narchive = {file:?}\nbuild = {{ backend = {:?}, options = {{ {} }} }}\n",
        release.version, release.backend, release.options
    );
    if !repack {
        entry.push_str(&format!("sha256 = {:?}\n", release.sha256));
    }
    for dependency in release.dependencies {
        index(registry, dependency);
        entry.push_str(&format!(
            "[[version.dependency]]\nname = {:?}\nreq = \"={}\"\n",
            dependency.name, dependency.version,
        ));
    }
    write(
        &registry.join(format!("index/{}.toml", release.name)),
        entry,
    );
}

fn fixture_archive(release: &Release, upstream: &[u8]) -> Vec<u8> {
    let mut source = tar::Archive::new(flate2::read::GzDecoder::new(upstream));
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    let mut entries = source
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| !entry.header().entry_type().is_pax_global_extensions());
    let first = entries.next().unwrap();
    let root = first
        .path()
        .unwrap()
        .components()
        .next()
        .unwrap()
        .as_os_str()
        .to_owned();
    for mut entry in std::iter::once(first).chain(entries) {
        let path = entry.path().unwrap().into_owned();
        assert!(path.starts_with(&root) && path != Path::new(&root).join("recipe.toml"));
        let mut header = entry.header().clone();
        if release.name == LIBPNG.name && path == Path::new(&root).join("CMakeLists.txt") {
            // Artifact capture requires regular files; keep libpng's aliases using its copy path.
            let mut cmake = String::new();
            entry.read_to_string(&mut cmake).unwrap();
            let condition = "if(CMAKE_HOST_WIN32 AND NOT CYGWIN)";
            assert_eq!(cmake.matches(condition).count(), 2);
            let cmake = cmake.replace(condition, "if(TRUE)");
            header.set_size(cmake.len() as u64);
            archive
                .append_data(&mut header, path, cmake.as_bytes())
                .unwrap();
        } else {
            archive.append_data(&mut header, path, &mut entry).unwrap();
        }
    }
    if release.recipe.is_empty() {
        return archive.into_inner().unwrap().finish().unwrap();
    }
    let recipe = format!(
        "recipe = 2\n[package]\nname = {:?}\nversion = {:?}\n[source]\nurl = {:?}\nchecksum = \"{}\"\n{}",
        release.name,
        release.version,
        release.url,
        Digest::of(upstream),
        release.recipe
    );
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(recipe.len() as u64);
    archive
        .append_data(
            &mut header,
            Path::new(&root).join("recipe.toml"),
            recipe.as_bytes(),
        )
        .unwrap();
    archive.into_inner().unwrap().finish().unwrap()
}

fn install(root: &Path, release: &Release) {
    let registry = root.join("registry");
    write(
        &registry.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://compat.fixture.invalid/'\n",
    );
    index(&registry, release);
    write(
        &root.join("dorn.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{}']\n[registries]\nfixture = {{ url = 'registry' }}\n[dependencies]\n{:?} = {{ registry = 'fixture', version = \"={}\" }}\n",
            Target::host(),
            release.name,
            release.version,
        ),
    );
    let output = success(
        Command::new(env!("CARGO_BIN_EXE_dorn"))
            .current_dir(root)
            .args(["--offline", "--cache-dir", "cache", "install", "--prefix"])
            .arg(root.join("prefix")),
    );
    let output = String::from_utf8(output.stdout).unwrap();
    for installed in std::iter::once(release).chain(release.dependencies.iter().copied()) {
        assert!(
            output.contains(&format!(
                "installed {} {} -> ",
                installed.name, installed.version
            )),
            "{output}"
        );
    }
}

fn consume(root: &Path, language: &str, link: &str, source: &str) {
    let extension = if language == "C" { "c" } else { "cc" };
    write(&root.join(format!("main.{extension}")), source);
    write(
        &root.join("CMakeLists.txt"),
        format!(
            r#"
cmake_minimum_required(VERSION 3.24)
project(compat_consumer LANGUAGES {language})
set(CMAKE_C_STANDARD 11)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_PREFIX_PATH "${{CMAKE_CURRENT_SOURCE_DIR}}/prefix")
function(archive var)
  set(CMAKE_FIND_LIBRARY_SUFFIXES "${{CMAKE_STATIC_LIBRARY_SUFFIX}}")
  find_library(${{var}} NAMES ${{ARGN}} PATHS "${{CMAKE_PREFIX_PATH}}"
    PATH_SUFFIXES lib lib64 NO_DEFAULT_PATH REQUIRED)
  set(${{var}} "${{${{var}}}}" PARENT_SCOPE)
endfunction()
add_executable(consumer main.{extension})
target_include_directories(consumer PRIVATE "${{CMAKE_PREFIX_PATH}}/include")
{link}
enable_testing()
add_test(NAME consumer COMMAND consumer)
"#
        ),
    );
    success(Command::new("cmake").current_dir(root).args([
        "-S",
        ".",
        "-B",
        "consumer",
        "-G",
        "Ninja",
        "-DCMAKE_BUILD_TYPE=Release",
    ]));
    success(
        Command::new("cmake")
            .current_dir(root)
            .args(["--build", "consumer"]),
    );
    success(Command::new("ctest").current_dir(root).args([
        "--test-dir",
        "consumer",
        "--output-on-failure",
    ]));
}

macro_rules! package {
    ($name:ident, $id:literal, $version:literal, $url:expr, $sha256:literal,
        $backend:literal, $options:expr, $recipe:expr, $deps:expr) => {
        const $name: Release = Release {
            name: $id,
            version: $version,
            url: $url,
            sha256: $sha256,
            backend: $backend,
            options: $options,
            recipe: $recipe,
            dependencies: $deps,
        };
    };
}

macro_rules! consumer {
    ($(#[$attr:meta])* $test:ident, $release:ident, $language:literal, $link:literal, $source:literal) => {
        $(#[$attr])*
        #[test]
        #[ignore = "downloads pinned upstream sources and needs a native toolchain"]
        fn $test() {
            let temp = tempfile::tempdir().unwrap();
            install(temp.path(), &$release);
            consume(temp.path(), $language, $link, $source);
        }
    };
}

package!(
    ZLIB,
    "madler/zlib",
    "1.3.1",
    // The fossils URL can return an HTML challenge instead of the archive.
    if cfg!(target_os = "macos") {
        "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz"
    } else {
        "https://zlib.net/fossils/zlib-1.3.1.tar.gz"
    },
    "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
    "cmake",
    r#""cmake.ZLIB_BUILD_EXAMPLES" = "OFF", "cmake.CMAKE_PLATFORM_NO_VERSIONED_SONAME" = "ON""#,
    "",
    &[]
);
consumer!(
    zlib,
    ZLIB,
    "C",
    r#"
archive(zlib zlibstatic z)
target_link_libraries(consumer PRIVATE ${zlib})
"#,
    r#"
#include <string.h>
#include <zlib.h>
int main(void) { return strcmp(zlibVersion(), "1.3.1") != 0; }
"#
);

package!(
    FMT,
    "fmtlib/fmt",
    "11.2.0",
    "https://codeload.github.com/fmtlib/fmt/tar.gz/refs/tags/11.2.0",
    "bc23066d87ab3168f27cef3e97d545fa63314f5c79df5ea444d41d56f962c6af",
    "cmake",
    r#""cmake.FMT_TEST" = "OFF""#,
    "",
    &[]
);
consumer!(
    fmt,
    FMT,
    "CXX",
    r#"
find_package(fmt CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE fmt::fmt)
"#,
    r#"
#include <fmt/format.h>
int main() { return fmt::format("hex={:x}", 42) != "hex=2a"; }
"#
);

package!(
    SPDLOG,
    "gabime/spdlog",
    "1.15.3",
    "https://codeload.github.com/gabime/spdlog/tar.gz/refs/tags/v1.15.3",
    "15a04e69c222eb6c01094b5c7ff8a249b36bb22788d72519646fb85feb267e67",
    "cmake",
    r#""cmake.SPDLOG_BUILD_EXAMPLE" = "OFF", "cmake.SPDLOG_FMT_EXTERNAL" = "ON""#,
    "",
    &[&FMT]
);
consumer!(
    spdlog,
    SPDLOG,
    "CXX",
    r#"
find_package(fmt CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
find_package(spdlog CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE spdlog::spdlog)
"#,
    r#"
#include <sstream>
#include <spdlog/logger.h>
#include <spdlog/sinks/ostream_sink.h>
int main() {
    std::ostringstream output;
    spdlog::logger logger("consumer", std::make_shared<spdlog::sinks::ostream_sink_st>(output));
    logger.set_pattern("%v");
    logger.info("answer={}", 42);
    return output.str().find("answer=42") != 0;
}
"#
);

package!(
    JSON,
    "nlohmann/json",
    "3.12.0",
    "https://codeload.github.com/nlohmann/json/tar.gz/refs/tags/v3.12.0",
    "4b92eb0c06d10683f7447ce9406cb97cd4b453be18d7279320f7b2f025c10187",
    "cmake",
    r#""cmake.JSON_BuildTests" = "OFF""#,
    "",
    &[]
);
consumer!(
    nlohmann_json,
    JSON,
    "CXX",
    r#"
find_package(nlohmann_json CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE nlohmann_json::nlohmann_json)
"#,
    r#"
#include <nlohmann/json.hpp>
int main() { return nlohmann::json::parse(R"({"answer":42})").at("answer") != 42; }
"#
);

package!(
    CATCH2,
    "catchorg/catch2",
    "3.8.1",
    "https://codeload.github.com/catchorg/Catch2/tar.gz/refs/tags/v3.8.1",
    "18b3f70ac80fccc340d8c6ff0f339b2ae64944782f8d2fca2bd705cf47cadb79",
    "cmake",
    r#""cmake.CATCH_BUILD_TESTING" = "OFF""#,
    "",
    &[]
);
consumer!(
    catch2,
    CATCH2,
    "CXX",
    r#"
find_package(Catch2 CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE Catch2::Catch2WithMain)
"#,
    r#"
#include <catch2/catch_test_macros.hpp>
TEST_CASE("installed Catch2") { REQUIRE(2 + 3 == 5); }
"#
);

package!(
    GOOGLETEST,
    "google/googletest",
    "1.17.0",
    "https://codeload.github.com/google/googletest/tar.gz/refs/tags/v1.17.0",
    "65fab701d9829d38cb77c14acdc431d2108bfdbf8979e40eb8ae567edf10b27c",
    "cmake",
    r#""cmake.BUILD_GMOCK" = "OFF", "cmake.gtest_force_shared_crt" = "ON""#,
    "",
    &[]
);
consumer!(
    googletest,
    GOOGLETEST,
    "CXX",
    r#"
find_package(GTest CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE GTest::gtest_main)
"#,
    r#"
#include <gtest/gtest.h>
TEST(InstalledGTest, RunsTest) { EXPECT_EQ(2 + 3, 5); }
"#
);

package!(
    LIBPNG,
    "pnggroup/libpng",
    "1.6.47",
    "https://codeload.github.com/pnggroup/libpng/tar.gz/refs/tags/v1.6.47",
    "631a4c58ea6c10c81f160c4b21fa8495b715d251698ebc2552077e8450f30454",
    "cmake",
    r#""cmake.PNG_SHARED" = "OFF", "cmake.PNG_FRAMEWORK" = "OFF", "cmake.PNG_TESTS" = "OFF", "cmake.PNG_TOOLS" = "OFF", "cmake.ZLIB_USE_STATIC_LIBS" = "ON""#,
    "",
    &[&ZLIB]
);
consumer!(
    libpng,
    LIBPNG,
    "C",
    r#"
archive(png png16_static libpng16_static png16)
archive(zlib zlibstatic z)
target_link_libraries(consumer PRIVATE ${png} ${zlib})
if(UNIX)
  target_link_libraries(consumer PRIVATE m)
endif()
"#,
    r#"
#include <png.h>
int main(void) {
    png_structp png = png_create_write_struct(PNG_LIBPNG_VER_STRING, 0, 0, 0);
    if (!png) return 1;
    png_destroy_write_struct(&png, 0);
    return png_access_version_number() != 10647;
}
"#
);

package!(
    SQLITE,
    "sqlite/sqlite",
    "3.49.1",
    "https://www.sqlite.org/2025/sqlite-autoconf-3490100.tar.gz",
    "106642d8ccb36c5f7323b64e4152e9b719f7c0215acf5bfeac3d5e7f97b59254",
    "recipe",
    "",
    r#"
[[library]]
name = "sqlite3"
kind = "static"
sources = ["sqlite3.c"]
defines = { SQLITE_OMIT_LOAD_EXTENSION = "1" }
[[install]]
from = "sqlite3.h"
to = "include/sqlite3.h"
"#,
    &[]
);
consumer!(
    sqlite,
    SQLITE,
    "C",
    r#"
archive(sqlite sqlite3)
find_package(Threads REQUIRED)
target_link_libraries(consumer PRIVATE ${sqlite} Threads::Threads)
"#,
    r#"
#include <sqlite3.h>
int main(void) {
    sqlite3 *db = 0;
    sqlite3_stmt *stmt = 0;
    if (sqlite3_open(":memory:", &db) != SQLITE_OK) return 1;
    if (sqlite3_prepare_v2(db, "select 6 * 7", -1, &stmt, 0) != SQLITE_OK) return 2;
    int ok = sqlite3_step(stmt) == SQLITE_ROW && sqlite3_column_int(stmt, 0) == 42;
    sqlite3_finalize(stmt);
    return !ok || sqlite3_close(db) != SQLITE_OK;
}
"#
);

#[cfg(unix)]
package!(
    LUA,
    "lua/lua",
    "5.4.8",
    "https://www.lua.org/ftp/lua-5.4.8.tar.gz",
    "4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae",
    "recipe",
    "",
    r#"
[[step]]
program = "sh"
args = ["-ec", '''
cp -R src doc Makefile "$DORN_BUILD_DIR"
cd "$DORN_BUILD_DIR"
make -j2 posix CC="${CC:-cc}"
make install INSTALL_TOP="$DORN_INSTALL_DIR"
''']
"#,
    &[]
);
consumer!(
    #[cfg(unix)]
    lua,
    LUA,
    "C",
    r#"
archive(lua lua)
target_link_libraries(consumer PRIVATE ${lua} m ${CMAKE_DL_LIBS})
"#,
    r#"
#include <lauxlib.h>
int main(void) {
    lua_State *lua = luaL_newstate();
    if (!lua) return 1;
    int ok = luaL_dostring(lua, "return 6 * 7") == 0 && lua_tointeger(lua, -1) == 42;
    lua_close(lua);
    return !ok;
}
"#
);

package!(
    PCRE2,
    "pcre2/pcre2",
    "10.45.0",
    "https://codeload.github.com/PCRE2Project/pcre2/tar.gz/refs/tags/pcre2-10.45",
    "35ce7d21f511c4a81d7079164077d25fbc41af00f19e1b547801df905c5f0fab",
    "cmake",
    r#""cmake.PCRE2_BUILD_TESTS" = "OFF", "cmake.PCRE2_BUILD_PCRE2GREP" = "OFF""#,
    "",
    &[]
);
consumer!(
    pcre2,
    PCRE2,
    "C",
    r#"
archive(pcre2 pcre2-8-static pcre2-8)
target_link_libraries(consumer PRIVATE ${pcre2})
"#,
    r#"
#define PCRE2_STATIC
#define PCRE2_CODE_UNIT_WIDTH 8
#include <pcre2.h>
int main(void) {
    int error;
    PCRE2_SIZE offset;
    pcre2_code *re = pcre2_compile((PCRE2_SPTR)"^[a-z]+[0-9]+$", PCRE2_ZERO_TERMINATED, 0, &error, &offset, 0);
    if (!re) return 1;
    pcre2_match_data *data = pcre2_match_data_create_from_pattern(re, 0);
    int result = pcre2_match(re, (PCRE2_SPTR)"test42", 6, 0, 0, data, 0);
    pcre2_match_data_free(data);
    pcre2_code_free(re);
    return result != 1;
}
"#
);

package!(
    LIBUV,
    "libuv/libuv",
    "1.51.0",
    "https://codeload.github.com/libuv/libuv/tar.gz/refs/tags/v1.51.0",
    "27e55cf7083913bfb6826ca78cde9de7647cded648d35f24163f2d31bb9f51cd",
    "cmake",
    r#""cmake.LIBUV_BUILD_SHARED" = "OFF", "cmake.LIBUV_BUILD_TESTS" = "OFF""#,
    "",
    &[]
);
consumer!(
    libuv,
    LIBUV,
    "C",
    r#"
find_package(libuv CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE libuv::uv_a)
"#,
    r#"
#include <uv.h>
int main(void) {
    uv_loop_t loop;
    return uv_loop_init(&loop) != 0 || uv_loop_close(&loop) != 0;
}
"#
);

package!(
    YAML_CPP,
    "jbeder/yaml-cpp",
    "0.8.0",
    "https://codeload.github.com/jbeder/yaml-cpp/tar.gz/refs/tags/0.8.0",
    "fbe74bbdcee21d656715688706da3c8becfd946d92cd44705cc6098bb23b3a16",
    "cmake",
    // CMake 4 rejects this release's 3.4 policy minimum.
    if cfg!(target_os = "macos") {
        r#""cmake.YAML_CPP_BUILD_TESTS" = "OFF", "cmake.YAML_CPP_BUILD_TOOLS" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5""#
    } else {
        r#""cmake.YAML_CPP_BUILD_TESTS" = "OFF", "cmake.YAML_CPP_BUILD_TOOLS" = "OFF""#
    },
    "",
    &[]
);
consumer!(
    yaml_cpp,
    YAML_CPP,
    "CXX",
    r#"
find_package(yaml-cpp CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE yaml-cpp::yaml-cpp)
"#,
    r#"
#include <yaml-cpp/yaml.h>
int main() { return YAML::Load("answer: 42")["answer"].as<int>() != 42; }
"#
);

package!(
    INIH,
    "benhoyt/inih",
    "58.0.0",
    "https://codeload.github.com/benhoyt/inih/tar.gz/refs/tags/r58",
    "e79216260d5dffe809bda840be48ab0eec7737b2bb9f02d2275c1b46344ea7b7",
    "meson",
    r#""meson.with_INIReader" = "false""#,
    "",
    &[]
);
consumer!(
    inih,
    INIH,
    "C",
    r#"
archive(inih inih libinih)
target_link_libraries(consumer PRIVATE ${inih})
"#,
    r#"
#include <ini.h>
#include <string.h>
static int handle(void *out, const char *section, const char *name, const char *value) {
    *(int *)out = !strcmp(section, "test") && !strcmp(name, "answer") && !strcmp(value, "42");
    return 1;
}
int main(void) {
    int ok = 0;
    return ini_parse_string("[test]\nanswer=42\n", handle, &ok) || !ok;
}
"#
);

#[cfg(unix)]
package!(
    LIBOGG,
    "xiph/ogg",
    "1.3.5",
    "https://downloads.xiph.org/releases/ogg/libogg-1.3.5.tar.gz",
    "0eb4b4b9420a0f51db142ba3f9c64b333f826532dc0f48c6410ae51f4799b664",
    "autotools",
    "",
    "",
    &[]
);
consumer!(
    #[cfg(unix)]
    libogg,
    LIBOGG,
    "C",
    r#"
archive(ogg ogg)
target_link_libraries(consumer PRIVATE ${ogg})
"#,
    r#"
#include <ogg/ogg.h>
int main(void) {
    ogg_stream_state state;
    return ogg_stream_init(&state, 42) != 0 || ogg_stream_clear(&state) != 0;
}
"#
);
