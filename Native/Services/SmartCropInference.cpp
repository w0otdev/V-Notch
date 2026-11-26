#include "SmartCropInference.h"
#include "../vnotch_handle_registry.h"
#include "../vnotch_session_replacement.h"
#define ORT_API_MANUAL_INIT
#include <onnxruntime_cxx_api.h>
#include <array>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string_view>

namespace {
using Detection = vnotch::services::VnDetection;
using AppendDml = OrtStatus*(ORT_API_CALL*)(OrtSessionOptions*, int);

std::wstring ResolveNativeModuleDirectory() {
    HMODULE self = nullptr;
    if (!GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            reinterpret_cast<LPCWSTR>(&ResolveNativeModuleDirectory),
            &self) || !self) {
        throw std::runtime_error("Could not resolve VNotch.Native module handle");
    }
    std::wstring path(MAX_PATH, L'\0');
    while (true) {
        const DWORD len = GetModuleFileNameW(self, path.data(), static_cast<DWORD>(path.size()));
        if (len == 0) throw std::runtime_error("Could not resolve VNotch.Native module path");
        if (len < path.size()) {
            path.resize(len);
            break;
        }
        if (path.size() >= 32768) throw std::runtime_error("VNotch.Native module path too long");
        path.resize(path.size() * 2);
    }
    const size_t slash = path.find_last_of(L"\\/");
    if (slash == std::wstring::npos) throw std::runtime_error("Invalid VNotch.Native module path");
    path.resize(slash);
    return path;
}

std::mutex runtime_gate;
HMODULE runtime_module = nullptr;
size_t runtime_leases = 0;
bool runtime_dml_used = false;

// One loader reference while native sessions exist. Managed ONNX consumers own
// their own loader references; releasing ours cannot unload their runtime.
// This must be the first CropSession member so all Ort objects die before it.
class RuntimeLease {
public:
    RuntimeLease() {
        std::lock_guard lock(runtime_gate);
        if (runtime_module) { ++runtime_leases; return; }
        constexpr DWORD kLoadFlags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        const std::wstring module_dir = ResolveNativeModuleDirectory();
        HMODULE module = LoadLibraryExW((module_dir + L"\\onnxruntime.dll").c_str(), nullptr, kLoadFlags);
        if (!module) {
            module = LoadLibraryExW((module_dir + L"\\runtimes\\win-x64\\native\\onnxruntime.dll").c_str(),
                nullptr, kLoadFlags);
        }
        if (!module) throw std::runtime_error("ONNX Runtime unavailable");
        const auto get_api = reinterpret_cast<const OrtApiBase*(ORT_API_CALL*)()>(GetProcAddress(module, "OrtGetApiBase"));
        const OrtApi* api = get_api ? get_api()->GetApi(ORT_API_VERSION) : nullptr;
        if (!api) { FreeLibrary(module); throw std::runtime_error("Incompatible ONNX Runtime"); }
        Ort::InitApi(api);
        runtime_module = module;
        runtime_leases = 1;
    }

    ~RuntimeLease() {
        std::lock_guard lock(runtime_gate);
        if (--runtime_leases != 0) return;
        if (runtime_dml_used) return;
        // Serialize unload with the next acquisition, including failed session
        // construction and sessions still held by an in-flight inference.
        // No Ort objects remain. InitApi(nullptr) is a getter/no-op in ORT;
        // the next lease installs a fresh API before constructing any object.
        FreeLibrary(runtime_module);
        runtime_module = nullptr;
    }

    void PinForDirectMl() noexcept {
        std::lock_guard lock(runtime_gate);
        runtime_dml_used = true;
    }

    HMODULE Module() const noexcept {
        std::lock_guard lock(runtime_gate);
        return runtime_module;
    }

    RuntimeLease(const RuntimeLease&) = delete;
    RuntimeLease& operator=(const RuntimeLease&) = delete;
};

struct CropSession {
    RuntimeLease runtime;
    Ort::Env env{ORT_LOGGING_LEVEL_WARNING, "VNotch.SmartCrop"};
    Ort::Session session{nullptr};
    Ort::MemoryInfo memory = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
    std::vector<float> input = std::vector<float>(3 * 416 * 416);
    std::vector<float> output = std::vector<float>(3549 * 85);
    Ort::Value input_value{nullptr}, output_value{nullptr};
    std::wstring model;
    std::string input_name, output_name;
    bool dml = false;
    std::mutex gate;

    explicit CropSession(std::wstring path, bool prefer_dml) : model(std::move(path)) {
        try { Open(prefer_dml); }
        catch (...) { if (!prefer_dml) throw; Open(false); }
        constexpr std::array<int64_t, 4> input_shape{1, 3, 416, 416};
        constexpr std::array<int64_t, 3> output_shape{1, 3549, 85};
        input_value = Ort::Value::CreateTensor<float>(memory, input.data(), input.size(), input_shape.data(), input_shape.size());
        output_value = Ort::Value::CreateTensor<float>(memory, output.data(), output.size(), output_shape.data(), output_shape.size());
    }

    void Open(bool prefer_dml) {
        dml = false;
        vnotch::ReplaceSession(session, [&]() {
            Ort::SessionOptions options;
            options.SetGraphOptimizationLevel(GraphOptimizationLevel::ORT_ENABLE_ALL);
            options.SetExecutionMode(ExecutionMode::ORT_SEQUENTIAL);
            options.DisableMemPattern();
            options.DisableCpuMemArena();
            options.SetInterOpNumThreads(1); options.SetIntraOpNumThreads(1);
            if (prefer_dml) {
                const HMODULE module = runtime.Module();
                const auto append = module
                    ? reinterpret_cast<AppendDml>(GetProcAddress(module, "OrtSessionOptionsAppendExecutionProvider_DML"))
                    : nullptr;
                if (!append) throw std::runtime_error("DirectML provider unavailable");
                runtime.PinForDirectMl();
                Ort::ThrowOnError(append(options, 0));
            }
            Ort::Session candidate(env, model.c_str(), options);
            if (candidate.GetInputCount() != 1 || candidate.GetOutputCount() != 1 ||
                candidate.GetInputTypeInfo(0).GetTensorTypeAndShapeInfo().GetShape() != std::vector<int64_t>{1, 3, 416, 416} ||
                candidate.GetOutputTypeInfo(0).GetTensorTypeAndShapeInfo().GetShape() != std::vector<int64_t>{1, 3549, 85} ||
                candidate.GetInputTypeInfo(0).GetTensorTypeAndShapeInfo().GetElementType() != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT ||
                candidate.GetOutputTypeInfo(0).GetTensorTypeAndShapeInfo().GetElementType() != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT)
                throw std::runtime_error("Unexpected YOLOX model signature");
            Ort::AllocatorWithDefaultOptions allocator;
            input_name = candidate.GetInputNameAllocated(0, allocator).get();
            output_name = candidate.GetOutputNameAllocated(0, allocator).get();
            return candidate;
        });
        dml = prefer_dml;
    }

    void Run() {
        // A failed CPU fallback may have left an empty session. Never call ORT with it.
        if (!session) Open(false);
        const char* inputs[]{input_name.c_str()}, *outputs[]{output_name.c_str()};
        session.Run(Ort::RunOptions{nullptr}, inputs, &input_value, 1, outputs, &output_value, 1);
    }
};
vnotch::ImmortalHandleRegistry<CropSession> sessions;
}

VN_EXPORT int32_t vn_smartcrop_parse_yolox_and_nms(const float*, int32_t, int32_t, float,
    Detection*, int32_t, int32_t*, int32_t*) noexcept;

VN_EXPORT int32_t __stdcall vn_smartcrop_session_create(const wchar_t* model, int32_t model_length,
    const wchar_t* directory, int32_t directory_length, uint8_t prefer_dml,
    int64_t* out_handle, uint8_t* out_dml) noexcept {
    if (!model || model_length <= 0 || !directory || directory_length <= 0 || !out_handle || !out_dml)
        return VN_ERR_INVALID_ARG;
    std::wstring_view model_view(model, static_cast<size_t>(model_length));
    std::wstring_view dir_view(directory, static_cast<size_t>(directory_length));
    if (model_view.find(L'\0') != std::wstring_view::npos || dir_view.find(L'\0') != std::wstring_view::npos)
        return VN_ERR_INVALID_ARG;
    *out_handle = 0; *out_dml = 0;
    try {
        auto session = std::make_unique<CropSession>(std::wstring(model_view), prefer_dml != 0);
        *out_dml = session->dml ? 1 : 0;
        *out_handle = sessions.Add(std::move(session));
        return VN_OK;
    } catch (...) { return VN_ERR_FAIL; }
}

VN_EXPORT int32_t __stdcall vn_smartcrop_session_destroy(int64_t handle) noexcept {
    try { sessions.Remove(handle); return VN_OK; } catch (...) { return VN_ERR_FAIL; }
}

VN_EXPORT int32_t __stdcall vn_smartcrop_session_infer(int64_t handle, const uint8_t* pixels, int32_t length,
    int32_t width, int32_t height, int32_t stride, Detection* detections, int32_t capacity,
    int32_t* out_count, uint8_t* out_dml) noexcept {
    if (!out_count || !out_dml || capacity < 3549 || !detections) return VN_ERR_INVALID_ARG;
    *out_count = 0; *out_dml = 0;
    try {
        auto session = sessions.Acquire(handle);
        if (!session) return VN_ERR_INVALID_ARG;
        std::lock_guard lock(session->gate);
        float scale = 0;
        int rc = vn_smartcrop_preprocess_bgra32(pixels, length, width, height, stride,
            session->input.data(), static_cast<int32_t>(session->input.size()), &scale);
        if (rc != VN_OK) return rc;
        try { session->Run(); }
        catch (...) { if (!session->dml) throw; session->Open(false); session->Run(); }
        *out_dml = session->dml ? 1 : 0;
        int32_t raw = 0;
        return vn_smartcrop_parse_yolox_and_nms(session->output.data(), width, height, scale,
            detections, capacity, &raw, out_count);
    } catch (...) { return VN_ERR_FAIL; }
}
