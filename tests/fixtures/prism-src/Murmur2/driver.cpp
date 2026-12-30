// Prints Prism's CurseForge fingerprint (HashUtils.cpp, Algorithm::Murmur2) of
// deterministic inputs, using Prism's own libraries/murmur2 implementation.
#include "MurmurHash2.h"
#include <cstdio>
#include <string>
#include <vector>
#include <memory>
struct VecReader : Murmur2::Reader {
    const std::vector<char>& d; size_t pos = 0;
    VecReader(const std::vector<char>& v) : d(v) {}
    int read(char* s, int n) override { size_t k = std::min((size_t)n, d.size() - pos); for (size_t i = 0; i < k; i++) s[i] = d[pos + i]; pos += k; return (int)k; }
    bool eof() override { return pos >= d.size(); }
    void goToBeginning() override { pos = 0; }
};
// LCG bytes: x = x * 1103515245 + 12345 (mod 2^32), byte = x >> 16
static std::vector<char> lcg(size_t n, uint32_t seed) { std::vector<char> v(n); uint32_t x = seed; for (size_t i = 0; i < n; i++) { x = x * 1103515245u + 12345u; v[i] = (char)(x >> 16); } return v; }
int main() {
    auto filter = [](char c) { return (c == 9 || c == 10 || c == 13 || c == 32); };
    std::vector<std::pair<std::string, std::vector<char>>> cases;
    auto text = [&](const char* name, std::string s) { cases.push_back({name, std::vector<char>(s.begin(), s.end())}); };
    text("text:", "");
    text("text:a", "a");
    text("text:ab", "ab");
    text("text:abc", "abc");
    text("text:abcd", "abcd");
    text("text:abcde", "abcde");
    text("text:Hello, World!", "Hello, World!");
    text("text:white space", " \t\r\nwhite space\n");
    for (size_t n : {1, 2, 3, 4, 5, 7, 8, 1000, 65536, 4 * 1024 * 1024 + 7})
        cases.push_back({"lcg:" + std::to_string(n) + ":42", lcg(n, 42)});
    for (auto& [name, data] : cases) {
        VecReader r(data);
        // HashUtils.cpp: Murmur2::hash(reader, 4 * MiB, should_filter_out)
        printf("%s\t%u\n", name.c_str(), Murmur2::hash(&r, 4 * MiB, filter));
    }
}
