// Meeting a creature: turns real genome, senses, and species ancestry into
// two or three plain sentences, with no numbers tables or technical labels.
// Safe to change: phrasing, sentence style, or traits highlighted.

function countKinds(genomeSegments) {
  const counts = { body: 0, leaf: 0, mouth: 0, spike: 0, tail: 0, eye: 0, shell: 0, store: 0 };
  if (!Array.isArray(genomeSegments)) return counts;
  for (const seg of genomeSegments) {
    const k = seg && seg.kind;
    if (k && k in counts) {
      const mult = Math.max(1, seg.repeat || 1) * (seg.mirror ? 2 : 1) * Math.max(1, seg.radial || 1);
      counts[k] += mult;
    }
  }
  return counts;
}

function formatAgo(stepsAgo, stepsPerSecond = 150) {
  const secs = Math.max(1, Math.round(stepsAgo / Math.max(1, stepsPerSecond)));
  if (secs < 45) return "moments ago";
  if (secs < 90) return "a minute ago";
  const mins = Math.round(secs / 60);
  if (mins < 60) return `${mins} minutes ago`;
  const hrs = Math.round(mins / 60);
  return hrs === 1 ? "an hour ago" : `${hrs} hours ago`;
}

export function describeCreature(info, speciesList, currentStep, stepsPerSecond = 150) {
  if (!info) return null;
  const name = info.speciesName || "Nameless";
  const segs = (info.genome && info.genome.segments) || [];
  const counts = countKinds(segs);
  const senses = info.senses || {};
  const speciesMap = new Map((speciesList || []).map((s) => [s.id, s]));
  const sp = speciesMap.get(info.species);

  // Sentence 1: how it lives and senses.
  let habit = "";
  const isHunter = counts.mouth > 0 && (counts.spike > 0 || counts.tail > 0 || counts.eye > 0);
  if (isHunter && counts.eye > 0) {
    habit = "Hunts by sight";
  } else if (isHunter) {
    habit = "Hunts by scent and touch";
  } else if (counts.mouth > 0 && counts.leaf > 0) {
    habit = "Drinks the light and grazes on drifting food";
  } else if (counts.mouth > 0) {
    habit = "Feeds on drifting scraps in the water";
  } else if (counts.leaf > 0) {
    habit = "Gathers energy from the bright patches of water";
  } else if (info.segmentCount <= 1) {
    habit = "A single clear cell, living on quiet light";
  } else {
    habit = "Drifts gently through the sunlit water";
  }

  const extras = [];
  if (counts.tail > 0) extras.push("swims with a flexing tail");
  if (counts.shell > 0) extras.push("wears a pale shell");
  if (counts.spike > 0 && !isHunter) extras.push("carries sharp spines");
  if (counts.store > 0) extras.push("holds energy in swollen stores");
  if (counts.eye > 0 && !isHunter) extras.push("watches the water ahead");

  let firstSentence = habit;
  if (extras.length > 0 && info.segmentCount > 1) {
    firstSentence += ` and ${extras[0]}`;
  }
  firstSentence += ".";

  // Sentence 2: what it is experiencing right now (only when meaningful).
  let moodSentence = "";
  const energyFrac = info.maxEnergy > 0 ? info.energy / info.maxEnergy : 0.5;
  if (senses.eyeThreat > 0.25) {
    moodSentence = "Sensing danger close by.";
  } else if (senses.eyePrey > 0.25 && counts.mouth > 0) {
    moodSentence = "Tracking something moving ahead.";
  } else if (energyFrac > 0.82) {
    moodSentence = "Full of energy and close to dividing.";
  } else if (energyFrac < 0.24) {
    moodSentence = "Running low and searching for warmth.";
  } else if (info.growth < 0.85) {
    moodSentence = "Still young and growing into its shape.";
  }

  // Sentence 3: its line and ancestry.
  let lineSentence = "";
  if (sp && sp.parent && speciesMap.has(sp.parent)) {
    const parentName = speciesMap.get(sp.parent).name;
    const ago = formatAgo(Math.max(0, currentStep - (sp.firstSeen || 0)), stepsPerSecond);
    lineSentence = `Its line began ${ago}, from the ${parentName}.`;
  } else if (info.generation === 0) {
    lineSentence = "The founding cell from which every line here began.";
  } else {
    lineSentence = "Part of the founding line that opened this world.";
  }

  const sentences = [firstSentence];
  if (moodSentence) sentences.push(moodSentence);
  sentences.push(lineSentence);

  return {
    name,
    body: sentences.join(" "),
  };
}
