"""
AI Auto-Sync Lyrics Aligner (Forced Alignment)
Yêu cầu cài đặt:
  pip install stable-ts torch

Usage:
  python ai_lyrics_aligner.py <audio_path> <text_path> [language]

  language: ISO-639-1 code (e.g. 'vi', 'en', 'ja').
            Omit or pass 'auto' to let Whisper detect automatically.
"""

import sys
import json
import tempfile
import os
import warnings
import contextlib

# Enable MPS fallback to CPU for operators that are not supported on MPS natively (like SparseMPS)
os.environ["PYTORCH_ENABLE_MPS_FALLBACK"] = "1"
# Tauri Mac GUI doesn't inherit /usr/local/bin or /opt/homebrew/bin in PATH, so ffmpeg is missing
os.environ["PATH"] += os.pathsep + "/usr/local/bin" + os.pathsep + "/opt/homebrew/bin"
import io

# Suppress warning outputs from PyTorch/Whisper
warnings.filterwarnings("ignore")

# Redirect stdout to stderr during import/model download so only LRC output goes to stdout
@contextlib.contextmanager
def stdout_to_stderr():
    """Temporarily redirect stdout to stderr (captures tqdm/download progress)."""
    old_stdout = sys.stdout
    sys.stdout = sys.stderr
    try:
        yield
    finally:
        sys.stdout = old_stdout

def format_timestamp(seconds):
    """Formats seconds into [MM:SS.xx] LRC format."""
    m = int(seconds // 60)
    s = int(seconds % 60)
    ms = int(round((seconds - int(seconds)) * 100))
    # handle rounding up to 100
    if ms >= 100:
        ms = 99
    return f"[{m:02d}:{s:02d}.{ms:02d}]"

def align_lyrics(audio_path, text_path):
    # Redirect stdout to stderr for the entire heavy-lifting phase.
    # This ensures model download progress, tqdm bars, and any stray
    # print() calls from stable-ts / whisper / torch never pollute
    # the LRC output on stdout.
    with stdout_to_stderr():
        try:
            import stable_whisper
            import torch
        except ImportError:
            print("ERROR: Missing stable-ts or torch. Please run 'pip3.11 install stable-ts torch'.", file=sys.stderr)
            sys.exit(1)

        if not os.path.exists(audio_path):
            print(f"ERROR: Audio file not found at {audio_path}", file=sys.stderr)
            sys.exit(1)
            
        with open(text_path, 'r', encoding='utf-8') as f:
            # Read lines, keeping only non-empty ones
            lines = [line.strip() for line in f if line.strip()]
            
        if not lines:
            print("ERROR: Lyrics text is empty.", file=sys.stderr)
            sys.exit(1)

        # Use CUDA if available (Windows/Linux with NVIDIA GPU).
        # Fallback to CPU for universally reliable cross-platform execution (Intel/ARM/Mac).
        # We explicitly avoid MPS (Apple Silicon GPU) due to lack of SparseTensor support 
        # in PyTorch which causes stable-ts to crash.
        device = "cuda" if torch.cuda.is_available() else "cpu"

        # Load the highly optimized 'tiny' model. Downloads automatically if missing.
        try:
            model = stable_whisper.load_model('tiny', device=device)
        except Exception as e:
            print(f"ERROR loading model: {e}", file=sys.stderr)
            sys.exit(1)

        # BUG-12: language is now passed as optional argv[3].
        # None means Whisper auto-detects (works for any language).
        language_arg = None
        if len(sys.argv) >= 4:
            lang = sys.argv[3].strip()
            if lang and lang.lower() != 'auto':
                language_arg = lang

        # Run forced alignment using the text lines
        if language_arg is None:
            print("Language not provided. Auto-detecting language...", file=sys.stderr)
            try:
                import whisper
                audio_tensor = whisper.load_audio(audio_path)
                audio_tensor = whisper.pad_or_trim(audio_tensor)
                
                # tiny model uses 80 n_mels
                n_mels = getattr(model.dims, 'n_mels', 80) if hasattr(model, 'dims') else 80
                mel = whisper.log_mel_spectrogram(audio_tensor, n_mels=n_mels).to(model.device)
                
                _, probs = model.detect_language(mel)
                language_arg = max(probs, key=probs.get)
                print(f"Detected language: {language_arg}", file=sys.stderr)
            except Exception as e:
                print(f"WARNING: Failed to detect language ({e}). Defaulting to 'en'.", file=sys.stderr)
                language_arg = "en"

        try:
            text_input = '\n'.join(lines)
            result = model.align(audio_path, text_input, language=language_arg, original_split=True)
        except Exception as e:
            print(f"ERROR during alignment: {e}", file=sys.stderr)
            sys.exit(1)
    
    # Output the aligned lyrics in LRC format
    for segment in result.segments:
        start_time = segment.start
        text = segment.text.strip()
        print(f"{format_timestamp(start_time)} {text}")

if __name__ == "__main__":
    if len(sys.argv) < 3:
        print("Usage: python ai_lyrics_aligner.py <audio_path> <text_path> [language]", file=sys.stderr)
        sys.exit(1)

    audio_path = sys.argv[1]
    text_path = sys.argv[2]
    # language is handled inside align_lyrics via sys.argv[3]

    align_lyrics(audio_path, text_path)
