#include <nlohmann/json.hpp>
#include <onnxruntime_cxx_api.h>
#include <openssl/evp.h>
#include <transcribe.h>

#include <algorithm>
#include <charconv>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <fcntl.h>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {
constexpr int frame = 512;
constexpr int context = 64;
constexpr int limit = 30 * 16000;
using Clock = std::chrono::steady_clock;

int number(std::string_view s, int low, int high) {
    int n = 0;
    auto end = s.data() + s.size();
    auto r = std::from_chars(s.data(), end, n);
    if (r.ec != std::errc{} || r.ptr != end || n < low || n > high)
        throw std::invalid_argument("argument");
    return n;
}

// Pass the verified inode to each loader, not a second lookup of the model name.
struct Model {
    int fd;
    std::string path;

    Model(const std::string &name, off_t bytes, std::string_view expected)
        : fd(open(name.c_str(), O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)),
          path("/proc/self/fd/" + std::to_string(fd)) {
        struct stat st{};
        if (fd < 0 || fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_size != bytes)
            throw std::runtime_error("model");
        void *data = mmap(nullptr, bytes, PROT_READ, MAP_PRIVATE, fd, 0);
        if (data == MAP_FAILED) throw std::runtime_error("map");
        unsigned char digest[32];
        int ok = EVP_Q_digest(nullptr, "SHA256", nullptr, data, bytes, digest, nullptr);
        munmap(data, bytes);
        if (!ok) throw std::runtime_error("digest");
        std::string hex;
        constexpr char digits[] = "0123456789abcdef";
        for (auto byte : digest) {
            hex += digits[byte >> 4];
            hex += digits[byte & 15];
        }
        if (hex != expected) throw std::runtime_error("digest");
    }
    ~Model() { close(fd); }
};

struct Turn {
    std::vector<float> pcm;
    int start = -1;
};

Turn capture(const std::string &dir, int threshold, int pre_roll_ms, int pause_ms) {
    Model vad(dir + "/silero_vad.onnx", 2327524,
              "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3");
    Ort::Env env(ORT_LOGGING_LEVEL_FATAL, "listen");
    Ort::SessionOptions options;
    options.SetIntraOpNumThreads(1);
    options.SetInterOpNumThreads(1);
    Ort::Session session(env, vad.path.c_str(), options);
    auto cpu = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
    float block[context + frame]{};
    float state[256]{};
    int64_t rate = 16000;
    const int64_t shape[] = {1, context + frame}, state_shape[] = {2, 1, 128};
    const char *inputs[] = {"input", "state", "sr"};
    const char *outputs[] = {"output", "stateN"};
    Ort::Value tensors[] = {
        Ort::Value::CreateTensor<float>(cpu, block, context + frame, shape, 2),
        Ort::Value::CreateTensor<float>(cpu, state, 256, state_shape, 3),
        Ort::Value::CreateTensor<int64_t>(cpu, &rate, 1, nullptr, 0),
    };
    Turn turn;
    turn.pcm.reserve(limit);
    int quiet = 0;
    while (turn.pcm.size() < limit) {
        const int offset = static_cast<int>(turn.pcm.size());
        int16_t raw[frame]; // Linux x86-64: native little endian
        auto bytes = std::fread(raw, 1, 2 * std::min(frame, limit - offset), stdin);
        if (std::ferror(stdin) || bytes % 2) throw std::runtime_error("pcm");
        if (!bytes) break;
        const int n = static_cast<int>(bytes / 2);
        for (int i = 0; i < n; ++i) block[context + i] = raw[i] / 32768.0f;
        turn.pcm.insert(turn.pcm.end(), block + context, block + context + n);
        // Pad only Silero's final frame. The PTT tail goes into ASR unpadded.
        std::fill(block + context + n, block + context + frame, 0.0f);
        auto out = session.Run(Ort::RunOptions{nullptr}, inputs, tensors, 3, outputs, 2);
        std::copy_n(out[1].GetTensorData<float>(), 256, state);
        std::copy_n(block + frame, context, block);
        if (out[0].GetTensorData<float>()[0] >= threshold / 100.0f) {
            if (turn.start < 0) turn.start = std::max(0, offset - pre_roll_ms * 16);
            quiet = 0;
        } else if (turn.start >= 0) {
            quiet += n;
            if (quiet >= pause_ms * 16) break;
        }
    }
    std::fclose(stdin);
    return turn;
}
} // namespace

int main(int argc, char **argv) try {
    if (argc < 3) return 2;
    const std::string dir = argv[1];
    int threads = number(argv[2], 1, 8);
    if ((threads & (threads - 1)) != 0) return 2;
    int times = 1;
    if (argc >= 5 && std::string_view(argv[argc - 2]) == "--repeat") {
        times = number(argv[argc - 1], 1, 20);
        argc -= 2;
    }
    if (argc != 3 && argc != 6) return 2;
    const int threshold = argc == 6 ? number(argv[3], 1, 99) : 50;
    const int pre_roll = argc == 6 ? number(argv[4], 0, 2000) : 256;
    const int pause = argc == 6 ? number(argv[5], 32, 5000) : 640;

    // Reserve the protocol pipe before loading either library; suppress native diagnostics and dumps.
    int reply = dup(STDOUT_FILENO);
    if (reply < 0 || !std::freopen("/dev/null", "w", stderr) || !std::freopen("/dev/null", "w", stdout)
        || unsetenv("TRANSCRIBE_DUMP_DIR") || prctl(PR_SET_DUMPABLE, 0)) return 3;
    auto turn = capture(dir, threshold, pre_roll, pause);
    auto emit = [&](const char *text, int64_t ms) {
        nlohmann::ordered_json row = {{"text", text}, {"samples", turn.pcm.size()}, {"stt_ms", ms}};
        auto line = row.dump() + '\n';
        if (dprintf(reply, "%s", line.c_str()) < 0) throw std::runtime_error("output");
    };
    if (turn.start < 0) {
        for (int i = 0; i < times; ++i) emit("", 0);
        return 0;
    }
    auto begin = Clock::now();
    Model weights(dir + "/parakeet-ultra-Q4_K_M.gguf", 486280096,
                  "c69b7a5f9071a7afd8a1818ef7ae542c386c4b01ed0cac380c19a99947646bf9");
    transcribe_model_load_params load;
    transcribe_model_load_params_init(&load);
    load.backend = TRANSCRIBE_BACKEND_CPU;
    transcribe_session_params params;
    transcribe_session_params_init(&params);
    params.n_threads = threads;
    transcribe_session *raw = nullptr;
    if (transcribe_open(weights.path.c_str(), &load, &params, &raw) != TRANSCRIBE_OK) return 4;
    std::unique_ptr<transcribe_session, decltype(&transcribe_session_free)> session(raw, transcribe_session_free);
    for (int i = 0; i < times; ++i) {
        if (i) begin = Clock::now();
        int count = static_cast<int>(turn.pcm.size()) - turn.start;
        if (transcribe_run(session.get(), turn.pcm.data() + turn.start, count, nullptr) != TRANSCRIBE_OK) return 5;
        auto text = transcribe_full_text(session.get());
        if (!text) return 5;
        emit(text, std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - begin).count());
    }
    return 0;
} catch (const std::invalid_argument &) {
    return 2;
} catch (const Ort::Exception &) {
    return 6;
} catch (...) {
    return 7;
}
