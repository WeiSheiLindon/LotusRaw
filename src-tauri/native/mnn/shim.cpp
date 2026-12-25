// C interface to the parts of MNN that AI denoise needs, so Rust doesn't depend on MNN's C++ ABI.
// One session of a one-input, one-output RGB image model, on the GPU (OpenCL) or on the CPU.
#include <MNN/Interpreter.hpp>
#include <cstdio>
#include <memory>
#include <vector>

#if defined(_WIN32)
#define SHIM_API extern "C" __declspec(dllexport)
#else
#define SHIM_API extern "C" __attribute__((visibility("default")))
#endif

struct RrModel {
    std::unique_ptr<MNN::Interpreter> net;
    MNN::BackendConfig backend;
    MNN::Session* session = nullptr;
    MNN::Tensor* input = nullptr;
    MNN::Tensor* output = nullptr;
    int width = 0, height = 0;
};

static RrModel* fail(char* error, size_t size, const char* message) {
    snprintf(error, size, "%s", message);
    return nullptr;
}

SHIM_API void rr_mnn_destroy(RrModel* model) { delete model; }

// opencl_mode: MNN's OpenCL mode flags (memory type + tuning level), or 0 to run on the CPU.
// cache_file: where the compiled and tuned OpenCL kernels are kept between runs.
SHIM_API RrModel* rr_mnn_create(const void* data, size_t size, const char* cache_file, int opencl_mode, int fp16,
                                int threads, int width, int height, char* error, size_t error_size) {
    auto model = std::make_unique<RrModel>();
    model->net.reset(MNN::Interpreter::createFromBuffer(data, size));
    if (!model->net) return fail(error, error_size, "the model can't be read");
    model->net->setSessionMode(MNN::Interpreter::Session_Release);

    const bool gpu = opencl_mode != 0;
    if (gpu) model->net->setCacheFile(cache_file);
    MNN::ScheduleConfig config;
    config.type = gpu ? MNN_FORWARD_OPENCL : MNN_FORWARD_CPU;
    if (gpu) {
        config.mode = opencl_mode;
    } else {
        config.numThread = threads;
    }
    model->backend.precision = fp16 ? MNN::BackendConfig::Precision_Low : MNN::BackendConfig::Precision_High;
    model->backend.power = MNN::BackendConfig::Power_High;
    config.backendConfig = &model->backend;
    model->session = model->net->createSession(config);
    if (!model->session) return fail(error, error_size, "the session can't be created");
    // MNN quietly picks the CPU when OpenCL can't be used, so ask which backend it really chose.
    int backends[4] = {-1, -1, -1, -1};
    if (gpu && (!model->net->getSessionInfo(model->session, MNN::Interpreter::BACKENDS, backends) ||
                backends[0] != MNN_FORWARD_OPENCL)) {
        return fail(error, error_size, "OpenCL isn't available on this device");
    }

    model->input = model->net->getSessionInput(model->session, nullptr);
    if (!model->input) return fail(error, error_size, "the model has no input");
    model->net->resizeTensor(model->input, {1, 3, height, width});
    model->net->resizeSession(model->session);
    int status = -1;
    if (!model->net->getSessionInfo(model->session, MNN::Interpreter::RESIZE_STATUS, &status) || status != 0) {
        return fail(error, error_size, "there is too little memory for this tile size");
    }
    model->output = model->net->getSessionOutput(model->session, nullptr);
    if (!model->output || model->output->elementSize() < width * height * 3) {
        return fail(error, error_size, "the model returned an unexpected size");
    }
    if (gpu) model->net->updateCacheFile(model->session);
    model->net->releaseModel();
    model->width = width;
    model->height = height;
    return model.release();
}

// Runs one planar RGB tile (3 x height x width floats). Returns 0, or an error code.
SHIM_API int rr_mnn_run(RrModel* model, const float* input, float* output) {
    const std::vector<int> shape{1, 3, model->height, model->width};
    std::unique_ptr<MNN::Tensor> in(
        MNN::Tensor::create<float>(shape, const_cast<float*>(input), MNN::Tensor::CAFFE));
    if (!model->input->copyFromHostTensor(in.get())) return -2;
    const int code = model->net->runSession(model->session);
    if (code != 0) return code;
    std::unique_ptr<MNN::Tensor> out(MNN::Tensor::create<float>(shape, output, MNN::Tensor::CAFFE));
    return model->output->copyToHostTensor(out.get()) ? 0 : -3;
}
