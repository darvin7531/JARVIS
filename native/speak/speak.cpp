#include "helper.h"
#include <nlohmann/json.hpp>
#include <algorithm>
#include <charconv>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <iostream>
#include <string_view>

namespace {
constexpr int rate = 44100;
static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__);

bool write_frame(const TextToSpeech::SynthesisResult& result) {
    if (result.duration.size() != 1) return false;
    const float seconds = result.duration.front();
    if (!(seconds > 0 && seconds <= 30)) return false;
    const auto count = static_cast<size_t>(seconds * rate);
    if (!count || count > result.wav.size()) return false;
    std::vector<int16_t> pcm(count);
    for (size_t i = 0; i < count; ++i) {
        const float sample = result.wav[i];
        if (!std::isfinite(sample)) return false;
        pcm[i] = static_cast<int16_t>(std::lround(std::clamp(sample, -1.0f, 1.0f) * 32767));
    }
    const uint32_t bytes = count * sizeof(int16_t);
    return std::fwrite(&bytes, sizeof(bytes), 1, stdout) == 1 &&
           std::fwrite(pcm.data(), 1, bytes, stdout) == bytes && std::fflush(stdout) == 0;
}

bool parse_phrase(const std::string& line, std::string& lang, std::string& text) {
    const auto obj = nlohmann::json::parse(line, nullptr, false);
    if (obj.size() != 2 || !obj.contains("text") || !obj.at("text").is_string() ||
        !obj.contains("lang") || !obj.at("lang").is_string()) return false;
    lang = obj.at("lang").get<std::string>();
    text = obj.at("text").get<std::string>();
    // JSON parsing has already validated UTF-8. Count one leading byte per scalar.
    return (lang == "ru" || lang == "en" || lang == "na") &&
           text.find_first_not_of(" \t\r\n") != std::string::npos &&
           text.find('\0') == std::string::npos &&
           std::count_if(text.begin(), text.end(), [](unsigned char ch) {
               return (ch & 0xc0) != 0x80;
           }) <= 240;
}
} // namespace

int main(int argc, char** argv) try {
    if (argc != 4 && argc != 5) return 2;
    const std::string models = argv[1], threads = argv[2], style = argv[3];
    if (threads != "1" && threads != "2" && threads != "4" && threads != "8") return 2;
    if (style.size() != 2 || (style[0] != 'M' && style[0] != 'F') ||
        style[1] < '1' || style[1] > '5') return 2;
    int steps = 8;
    if (argc == 5) {
        const std::string_view arg = argv[4];
        const auto end = arg.data() + arg.size();
        const auto parsed = std::from_chars(arg.data(), end, steps);
        if (parsed.ec != std::errc{} || parsed.ptr != end || steps < 1 || steps > 32) return 2;
    }

    // Reserve stdout for framed PCM; never forward helper or runtime diagnostics.
    std::cout.setstate(std::ios::failbit);
    std::cerr.setstate(std::ios::failbit);
    Ort::ThreadingOptions pool;
    pool.SetGlobalIntraOpNumThreads(threads[0] - '0');
    pool.SetGlobalInterOpNumThreads(1);
    pool.SetGlobalSpinControl(0);
    Ort::Env env(pool, [](void*, OrtLoggingLevel, const char*, const char*, const char*, const char*) {}, nullptr);
    Ort::SessionOptions options;
    options.DisablePerSessionThreads();
    const auto dir = models + "/onnx";
    const auto config = loadCfgs(dir);
    if (config.ae.sample_rate != rate) return 3;
    const auto voice = loadVoiceStyle({models + "/voice_styles/" + style + ".json"}, false);
    auto processor = loadTextProcessor(dir);
    auto sessions = loadOnnxAll(env, dir, options);
    TextToSpeech tts(config, processor.get(), sessions.dp.get(), sessions.text_enc.get(),
                     sessions.vector_est.get(), sessions.vocoder.get());
    auto memory = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
    for (;;) {
        std::string line, lang, text;
        int ch;
        while ((ch = std::fgetc(stdin)) != EOF && ch != '\n') {
            if (ch == 0 || line.size() == 4096) return 2;
            line.push_back(static_cast<char>(ch));
        }
        if (std::ferror(stdin)) return 3;
        if (ch == EOF && line.empty()) return 0;
        if (!parse_phrase(line, lang, text)) return 2;
        // A single-item batch keeps Rust's phrase boundaries, including multibyte text.
        const auto result = tts.batch(memory, {text}, {lang}, voice, steps);
        clearTensorBuffers();
        if (!write_frame(result)) return 3;
    }
} catch (...) {
    return 3;
}
