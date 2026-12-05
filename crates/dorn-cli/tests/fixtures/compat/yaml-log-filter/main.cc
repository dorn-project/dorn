#include <pcre2.h>
#include <spdlog/sinks/stdout_sinks.h>
#include <spdlog/spdlog.h>
#include <yaml-cpp/yaml.h>

#include <memory>
#include <stdexcept>

int main(int argc, char** argv) try {
    if (argc != 2) throw std::runtime_error("usage: yaml-log-filter CONFIG.yaml");
    auto config = YAML::LoadFile(argv[1]);
    auto pattern = config["pattern"].as<std::string>();
    int error;
    PCRE2_SIZE offset;
    std::unique_ptr<pcre2_code, decltype(&pcre2_code_free)> regex(
        pcre2_compile(reinterpret_cast<PCRE2_SPTR>(pattern.data()), pattern.size(), 0, &error, &offset, nullptr),
        pcre2_code_free);
    if (!regex) throw std::runtime_error("invalid regular expression");
    std::unique_ptr<pcre2_match_data, decltype(&pcre2_match_data_free)> match(
        pcre2_match_data_create_from_pattern(regex.get(), nullptr), pcre2_match_data_free);
    if (!match) throw std::bad_alloc();
    auto log = spdlog::stdout_logger_mt("matches");
    log->set_pattern("%v");
    for (const auto& node : config["lines"]) {
        auto line = node.as<std::string>();
        int result = pcre2_match(regex.get(), reinterpret_cast<PCRE2_SPTR>(line.data()),
                                 line.size(), 0, 0, match.get(), nullptr);
        if (result == PCRE2_ERROR_NOMATCH) continue;
        if (result < 0) throw std::runtime_error("matching failed");
        auto bounds = pcre2_get_ovector_pointer(match.get()) + (result > 1 ? 2 : 0);
        log->info("{}", line.substr(bounds[0], bounds[1] - bounds[0]));
    }
    return 0;
} catch (const std::exception& error) {
    spdlog::error("{}", error.what());
    return 1;
}
