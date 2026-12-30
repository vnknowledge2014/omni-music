(() => {
  window.Scenes = window.Scenes || {};

  window.Scenes["dsp-stage"] = (root, opts = {}) => {
    return Stage.scene(root, {
      hold: opts.hold ?? 1.4,
      scrub: opts.scrub ?? 0.45,
      phone: "rest",
      beats: 3,
      build(tl, { q }) {
        const copy = q("[data-dsp-copy]");
        const control = q("[data-dsp-control]");
        const cols = q(".dsp-col");

        if (copy.length) {
          tl.fromTo(
            copy,
            { y: 36, opacity: 0.85 },
            { y: 0, opacity: 1, duration: 0.35, ease: "power3.out" },
            0
          );
        }
        if (control.length) {
          tl.fromTo(
            control,
            { scale: 0.86, y: 42 },
            { scale: 1, y: 0, duration: 0.45, ease: "power3.out" },
            0
          );
        }
        if (cols.length) {
          tl.fromTo(
            cols,
            { scaleY: 0.72, transformOrigin: "bottom center" },
            { scaleY: 1, stagger: 0.03, duration: 0.45, ease: "power2.out" },
            0.12
          );
        }
        // Gentle keynote camera pull settle across the second half of the pinned hold
        if (control.length) {
          tl.to(control, { scale: 1.03, duration: 0.4, ease: "power1.inOut" }, 0.55);
        }
      },
    });
  };
})();
