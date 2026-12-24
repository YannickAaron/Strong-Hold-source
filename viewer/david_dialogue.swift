// Optional, single-use macOS helper. Inputs: --availability or fixed event
// tags from the HUD. No chat, player names, files, network or simulation access.
import Foundation
import FoundationModels

// Keep both halves grounded in the event. In particular a breach does
// not tell us who made it, or whether David has men nearby.
struct Reply {
    let fact: String
    let opening: [String]
    let advice: [String]
    let challenge: [String]

    init(_ fact: String, _ opening: [String], _ advice: [String], _ challenge: [String]) {
        self.fact = fact
        self.opening = opening
        self.advice = advice
        self.challenge = challenge
    }
}

let events = [
    "breach": Reply("A gap opened in the player's walls.",
        ["A gap in your wall.", "I can see daylight.", "Your wall stands open."],
        ["Plug it with shields!", "Call your masons!", "Guard the keep, Freund."],
        ["Was I invited?", "Shall I use the gate?", "How very hospitable."]),
    "sealed": Reply("The player finished enclosing the keep.",
        ["A fine wall.", "No gaps now.", "Good stonework."],
        ["Keep a watch, Freund.", "Now man the towers.", "Mind the gate as well."],
        ["Will it stop a ram?", "How dear was the stone?", "But who holds the gate?"]),
    "hundred": Reply("A hundred now serve under the player's banner.",
        ["A hundred soldiers.", "A hundred strong.", "A hundred mouths."],
        ["Keep some in reserve.", "Mind your bread supply.", "A welcome sight, Freund."],
        ["How many can you feed?", "Can they march in step?", "But can they hold a line?"]),
    "twohundred": Reply("The player's army just reached two hundred.",
        ["Two hundred strong!", "Two hundred soldiers.", "Two hundred mouths."],
        ["Save a guard for home.", "Keep the mills turning.", "Well mustered, Freund."],
        ["Pity your bakers.", "What of your granary?", "How many guard your keep?"]),
    "player": Reply("The player just took the hill tower.",
        ["Your banner flies.", "The tower is yours.", "You took the hill."],
        ["Guard the stairs!", "Hold fast, Freund.", "Keep the watch tight."],
        ["For how long?", "Enjoy the view.", "Mind the stairs."]),
    "david": Reply("David just took the hill tower.",
        ["My banner flies.", "I have the tower.", "I hold the hill."],
        ["Cover the stairs!", "Watch the road, Freund.", "Stand with me."],
        ["How is the view below?", "Care for a climb?", "Your turn to climb."]),
    "race": Reply("Both rivals are close to victory on the hill.",
        ["A close race.", "Nearly there.", "So little time."],
        ["Stand firm!", "Hold fast!", "One last push!"],
        ["Dare you blink?", "Who will falter first?", "Every heartbeat counts."]),
    "taunt": Reply("The player just shouted a taunt.",
        ["Fine words.", "A sharp tongue.", "Such poetry!"],
        ["Save it for our foes.", "We share a banner.", "Easy, Freund."],
        ["Can your sword match it?", "Try that in the saddle.", "Now show me some steel."]),
]

// For these events let David write a new question. Limit the vocabulary
// to the subject and ordinary connecting words. Never put an unvalidated
// completion in the HUD, even when it came from the local model.
let questions = [
    "sealed": ("Your rival has finished enclosing the keep.", "A fine wall.", "stone wall walls masons mortar build built use used need spend cost hold"),
    "hundred": ("Your rival now has a hundred soldiers.", "A hundred strong.", "march ranks numbers formation pace line lead follow hold keep"),
    "twohundred": ("Your rival now has two hundred soldiers.", "Two hundred mouths.", "bread crust grain flour bakers mills feed spare bake last"),
    "david": ("You just took the hill tower.", "I hold the hill.", "climb stairs steps hill tower height heights view reach race"),
    "race": ("Both of you are close to victory.", "A close race.", "time moment breath heartbeat finish final move spare blink wait"),
]

func checkedQuestion(_ text: String, topic: String) -> String? {
    let line = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard line.last == "?", line.count <= 40, line.first?.isUppercase == true,
          line.dropLast().allSatisfy({ $0.isASCII && ($0.isLetter || $0 == " " || $0 == ",") }) else { return nil }
    let words = line.lowercased().dropLast().split(whereSeparator: { $0 == " " || $0 == "," })
    let starts = "how will would can could shall should do did dare have need enough what who when where is are".split(separator: " ")
    guard (3...8).contains(words.count), let first = words.first, starts.contains(first) else { return nil }
    let subjects = Set(topic.split(separator: " "))
    let common = """
        i me my you your our we us all they their them it a an the this that those such so
        much many more long far high well still yet now again then sir for of at on to from
        with in by and up down through out there every each how is are do did will can enough
        """.split(whereSeparator: \.isWhitespace)
    guard !subjects.isDisjoint(with: words), Set(words.dropFirst()).isSubset(of: subjects.union(common)) else { return nil }
    return line
}

@available(macOS 26, *)
func question(_ fact: String, opening: String, topic: String) async throws -> String? {
    let session = LanguageModelSession(instructions: """
        Speak as Lord David, a cool, dry-witted medieval knight, to a rival player.
        Reply only with a short teasing question in English, three to seven words.
        No names or numbers. Do not invent events, units, places or promises.
        """)
    let word = topic.split(separator: " ")[0]
    let prompt = """
        \(fact) You have said: "\(opening)" Write only the question that follows. \
        Include the exact word '\(word)'. Keep it practical, polite and understated. No insults, magic, or mentions of wit.
        """
    let reply = try await session.respond(to: prompt, options: GenerationOptions(maximumResponseTokens: 32))
    return checkedQuestion(reply.content, topic: topic)
}

// The menu and every new reply check the same local model. Readiness can
// change between them. The menu query never creates a generation session.
enum ModelStatus: String {
    case ready, oldOS, ineligible, disabled, notReady, noEnglish, unavailable
}

func modelStatus() -> ModelStatus {
    guard #available(macOS 26, *) else { return .oldOS }
    let model = SystemLanguageModel.default
    switch model.availability {
    case .available:
        return model.supportsLocale(Locale(identifier: "en-US")) ? .ready : .noEnglish
    case .unavailable(let reason):
        switch reason {
        case .deviceNotEligible: return .ineligible
        case .appleIntelligenceNotEnabled: return .disabled
        case .modelNotReady: return .notReady
        @unknown default: return .unavailable
        }
    }
}

@available(macOS 26, *)
func respond(_ args: [String]) async throws {
    guard args.count == 4, let event = events[args[0]],
          ["ally", "rival"].contains(args[1]),
          ["small", "large", "huge"].contains(args[2]),
          ["open", "walled", "high", "low", "contested"].contains(args[3]),
          modelStatus() == .ready else { return }
    let ally = args[1] == "ally"
    if !ally, let (fact, opening, topic) = questions[args[0]],
       let line = try? await question(fact, opening: opening, topic: topic) {
        print("\(opening) \(line)")
        return
    }
    let endings = ally ? event.advice : event.challenge
    let root = DynamicGenerationSchema(name: "Dispatch", properties: [
        .init(name: "opening", schema: DynamicGenerationSchema(name: "Remark", anyOf: event.opening)),
        .init(name: "retort", schema: DynamicGenerationSchema(name: "Response", anyOf: endings))
    ])
    let schema = try GenerationSchema(root: root, dependencies: [])
    let session = LanguageModelSession(instructions: """
        You are Lord David, a dry-witted medieval commander speaking directly to the player.
        Compose one coherent two-part remark. Match the second half to the first.
        For a huge army think of bread; for a small force think of guards.
        High means you hold the hill, low means the player holds it.
        """)
    let prompt = "\(event.fact) Address your \(args[1]). Their army: \(args[2]). Position: \(args[3])."
    let result = try await session.respond(to: prompt, schema: schema)
    let first = try result.content.value(String.self, forProperty: "opening")
    let second = try result.content.value(String.self, forProperty: "retort")
    guard event.opening.contains(first), endings.contains(second) else { return }
    print("\(first) \(second)")
}

if CommandLine.arguments.dropFirst().elementsEqual(["--availability"]) {
    print(modelStatus().rawValue)
} else if #available(macOS 26, *) {
    try? await respond(Array(CommandLine.arguments.dropFirst()))
}
