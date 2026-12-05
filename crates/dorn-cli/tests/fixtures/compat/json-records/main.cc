#include <fmt/format.h>
#include <nlohmann/json.hpp>
#include <sqlite3.h>

#include <fstream>
#include <memory>
#include <stdexcept>

int main(int argc, char** argv) try {
    if (argc != 2) throw std::runtime_error("usage: json-records INPUT.json");
    std::ifstream input(argv[1]);
    auto records = nlohmann::json::parse(input);
    sqlite3* connection = nullptr;
    const int opened = sqlite3_open(":memory:", &connection);
    std::unique_ptr<sqlite3, decltype(&sqlite3_close)> db(connection, sqlite3_close);
    if (opened != SQLITE_OK) throw std::runtime_error("could not open database");
    auto check = [&](int result) {
        if (result != SQLITE_OK) throw std::runtime_error(sqlite3_errmsg(db.get()));
    };
    check(sqlite3_exec(db.get(), "CREATE TABLE records(team TEXT, points INTEGER)", nullptr, nullptr, nullptr));
    auto prepare = [&](const char* sql) {
        sqlite3_stmt* stmt = nullptr;
        check(sqlite3_prepare_v2(db.get(), sql, -1, &stmt, nullptr));
        return std::unique_ptr<sqlite3_stmt, decltype(&sqlite3_finalize)>(stmt, sqlite3_finalize);
    };
    auto insert = prepare("INSERT INTO records VALUES (?, ?)");
    for (const auto& record : records) {
        auto team = record.at("team").get<std::string>();
        check(sqlite3_bind_text(insert.get(), 1, team.c_str(), -1, SQLITE_TRANSIENT));
        check(sqlite3_bind_int(insert.get(), 2, record.at("points").get<int>()));
        if (sqlite3_step(insert.get()) != SQLITE_DONE) throw std::runtime_error(sqlite3_errmsg(db.get()));
        check(sqlite3_reset(insert.get()));
    }
    auto select = prepare("SELECT team, SUM(points) FROM records GROUP BY team ORDER BY team");
    int result;
    while ((result = sqlite3_step(select.get())) == SQLITE_ROW) {
        fmt::print("{}: {}\n", reinterpret_cast<const char*>(sqlite3_column_text(select.get(), 0)),
                   sqlite3_column_int(select.get(), 1));
    }
    if (result != SQLITE_DONE) throw std::runtime_error(sqlite3_errmsg(db.get()));
    return 0;
} catch (const std::exception& error) {
    fmt::print(stderr, "{}\n", error.what());
    return 1;
}
