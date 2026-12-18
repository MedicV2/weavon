"use strict";

const motion = (() => {
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const pointer = matchMedia("(hover: hover) and (pointer: fine)");
  const pill = document.getElementById("pill");
  const deck = document.querySelector(".deck");
  const tabs = document.getElementById("tools");
  const panes = document.querySelector(".panes");
  const art = document.querySelector(".art");
  let slide, tilt, entrance;
  let frame = 0;

  const stiffness = 310, damping = 26;
  const duration = 600, fps = 60;
  const intervals = Math.round(duration * fps / 1000);
  const decay = damping / 2;
  const frequency = Math.sqrt(stiffness - decay ** 2);
  const frames = Array.from({ length: intervals + 1 }, (_, i) => {
    const t = i / fps;
    const wave = Math.cos(frequency * t) + decay / frequency * Math.sin(frequency * t);
    return i === intervals ? 1 : 1 - Math.exp(-decay * t) * wave;
  });

  function select(index, animate = true) {
    const start = (pill.getBoundingClientRect().left - tabs.getBoundingClientRect().left) / pill.offsetWidth;
    const moving = animate && !reduced.matches;
    slide?.cancel();
    slide = pill.animate((moving ? frames : [1]).map(p => ({
      transform: "translateX(" + 100 * (start + (index - start) * p) + "%)",
    })), { duration: moving ? duration : 0, fill: "forwards" });
    entrance?.cancel();
    if (moving) {
      entrance = panes.animate([
        { opacity: .55, transform: "translateY(8px)" }, { opacity: 1, transform: "none" },
      ], { duration: 300, easing: "cubic-bezier(.22,1,.36,1)" });
    }
  }

  function aim(x, y) {
    const start = getComputedStyle(deck).transform;
    tilt?.cancel();
    tilt = deck.animate([
      { transform: start },
      { transform: `perspective(440px) rotateX(${-y * 15}deg) rotateY(${x * 24}deg) translateX(${x * 10}px)` },
    ], { duration: 250, easing: "cubic-bezier(.22,1,.36,1)", fill: "forwards" });
  }

  art.addEventListener("pointermove", event => {
    if (reduced.matches || !pointer.matches || frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      const box = art.getBoundingClientRect();
      aim(2 * (event.clientX - box.left) / box.width - 1, 2 * (event.clientY - box.top) / box.height - 1);
    });
  });
  art.addEventListener("pointerleave", () => {
    cancelAnimationFrame(frame);
    frame = 0;
    if (tilt && !reduced.matches) aim(0, 0);
  });
  reduced.addEventListener("change", () => {
    cancelAnimationFrame(frame);
    frame = 0;
    tilt?.cancel();
    select([...tabs.querySelectorAll("button")].findIndex(b => b.getAttribute("aria-checked") === "true"), false);
  });
  return { select };
})();
