// Optional, single-use macOS helper. Inputs: --availability, fixed event tags from the HUD, or --chat with what the
// player just wrote to David on stdin. Everything stays in the model on this Mac: no player names, files, network or
// simulation access, and nothing is kept.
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
    "hello": Reply("The match begins. David greets the player.",
        ["Good morning.", "Lindschied greets you.", "So it begins."],
        ["Good to see your banner.", "Let us begin, Freund."],
        ["May the better castle win.", "Build well.", "Shall we?"]),
    "neighbour": Reply("The match begins. The two castles stand close together.",
        ["So close.", "We are neighbours.", "Only a short walk."],
        ["We share the watch, Freund."],
        ["I can smell your bread.", "Keep your goats at home.", "Shall I bring salt?"]),
    "recruits": Reply("The player just trained the first soldiers.",
        ["Drums behind your walls.", "Your first soldiers.", "Recruits?"],
        ["We will need them, Freund.", "Train them well."],
        ["So you do mean to fight.", "Can they march in step?", "Which end do they hold?"]),
    "engines": Reply("The player just built siege engines.",
        ["Siege engines?", "You brought carpenters.", "Big wheels."],
        ["Point them the right way."],
        ["My walls are flattered.", "Do they also float?", "You take me seriously."]),
    "away": Reply("The player's army is far away from home.",
        ["Your army is out.", "Busy elsewhere?", "A long march."],
        ["Leave a watch, Freund."],
        ["And your keep is alone.", "Shall I mind the castle?", "Who stayed at home?"]),
    "visitors": Reply("The soldiers of another lord attack the player's castle.",
        ["You have guests.", "Somebody at your gate?", "Not my banner."],
        ["Hold on, Freund!", "Man your walls!"],
        ["Do survive.", "I was here first.", "Will you hold?"]),
    "last": Reply("David's own castle has fallen. These are his last words.",
        ["Well fought.", "So this is how it ends.", "My banner falls."],
        ["Avenge me, Freund.", "It is up to you now."],
        ["I shall remember this.", "Do not gloat.", "Until next time."]),
    "again": Reply("David has fought this player before and remembers it.",
        ["You again.", "We have met before.", "A familiar banner."],
        ["Side by side this time.", "Good to have you here."],
        ["I made a few notes.", "I remember how you fight.", "Same mistakes today?"]),
    "unguarded": Reply("The player has hardly any soldiers.",
        ["Quiet walls.", "Nobody on watch?", "I count no soldiers."],
        ["Train some men, Freund.", "I cannot be everywhere."],
        ["Tempting.", "May I drop by?", "You make this easy."]),
    "march": Reply("David's army just left his castle.",
        ["My swords are on the road.", "Hear that? Marching boots.", "I am coming to visit."],
        ["Strike with me, Freund.", "Bring your men as well."],
        ["Light your fires.", "Is your gate shut?", "Do not trouble with supper."]),
    "atgate": Reply("David's army just reached the player's castle.",
        ["Knock, knock.", "A pleasant castle.", "Here we are."],
        ["Stand with me."],
        ["Will you greet your guests?", "I shall keep the curtains.", "Nobody at the door?"]),
    "razed": Reply("David's soldiers tore down some of the player's farms.",
        ["Your barns burn beautifully.", "One farm less.", "Such dry timber."],
        ["A pity about the harvest."],
        ["Who guards your fields?", "Will you miss it?", "You should post a watch."]),
    "raided": Reply("The player's soldiers tore down some of David's farms.",
        ["My fields!", "Burning farms?", "Enjoy the bonfire."],
        ["Lend me a hand, Freund.", "I could use your swords."],
        ["My riders are saddled.", "I know that game better.", "You will pay for the wheat."]),
    "rushed": Reply("The player's army stands before David's castle.",
        ["At my gate already?", "You brought friends.", "Visitors!"],
        ["Hold the line."],
        ["I was getting bored.", "So did I.", "Mind the step."]),
    "beaten": Reply("David's garrison destroyed the player's attack.",
        ["Is that all?", "They fought well. Briefly.", "So much for that."],
        ["Well held, Freund."],
        ["Send the next ones.", "Shall I send the bill?", "Do you need a moment?"]),
    "repelled": Reply("David's attack on the player failed.",
        ["This round is yours.", "Good walls.", "Noted."],
        ["I need more men, Freund.", "We try again."],
        ["I learn quickly.", "I will bring more men.", "Enjoy it while it lasts."]),
    "wounded": Reply("The player's men wounded David himself.",
        ["A scratch.", "You drew blood.", "Well struck."],
        ["Watch my back, Freund."],
        ["Now it is my turn.", "That was a mistake.", "Is that your best?"]),
    "struck": Reply("The player's lord was wounded.",
        ["That one hurt.", "Your lord looks pale.", "Careful up there."],
        ["Get him off the wall!", "Fall back to the keep!"],
        ["Shall we talk terms?", "Another?", "Did he see it coming?"]),
    "archers": Reply("Most of the player's army are archers.",
        ["Arrows against good steel?", "All bows, no shields.", "So many bows."],
        ["Add some shields, Freund."],
        ["Bold.", "What if we get close?", "We shall see."]),
    "steel": Reply("Most of the player's army wear heavy armour.",
        ["So much armour.", "Expensive men.", "How they shine."],
        ["A fine sight, Freund."],
        ["My crossbowmen are delighted.", "Can they still climb?", "I will try not to dent them."]),
    "riders": Reply("Much of the player's army is on horseback.",
        ["Fine horses.", "Knights against walls?", "A proud cavalry."],
        ["Ride down their archers!"],
        ["A pity about the stairs.", "Can they climb?", "Mind the pits."]),
    "fallen": Reply("Another lord has just been killed.",
        ["One chair less.", "Another lord gone.", "A quiet table tonight."],
        ["One rival less, Freund.", "On to the next."],
        ["Who is next, I wonder?", "Are you nervous?", "Fewer names to remember."]),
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

/// How he talks when it is not about the match: a few of these at random go before every answer, so that no single one
/// colours them all. Nothing in here may sound like something that happened.
let manner: [(String, String)] = [
    ("your castle is ugly", "It was not built to please you. It was built to keep people out."),
    ("do you like beer?", "After work, yes. You are the reason I am still at work."),
    ("i have 300 knights", "Then you also have 300 horses to feed. Good luck with that."),
    ("i am bored", "Then dig a moat. It got me through two winters."),
    ("you are a coward", "I am alive. People often confuse the two."),
    ("do you have kids?", "Not that I know of. I have a cook, he behaves like one."),
    ("you suck", "And still you write to me. Should I be flattered?"),
    ("what's your favourite colour", "Black. It hides the soot."),
    ("who is stronger, you or saladin?", "Saladin. But he is far away, and I am next door."),
    ("i am better than you", "Possible. It has not shown so far."),
    ("do you ever sleep", "Between two of your messages, if I am lucky."),
    ("my girlfriend says hi", "Tell her hello, and that she can do better."),
    ("sing me a song", "I sing once a year, in church, and people leave."),
    ("you are funny", "Do not tell my men. They think I am strict."),
    ("what is 2+2", "Four. My tax collector would say five."),
    ("i need a break", "Take one. Your castle will still be there. Probably."),
    ("are you scared of dogs", "No. I prefer them to most lords."),
    ("tell me something", "The bread is cheaper on my side. That is all you need to know."),
]

/// How he puts something he has to say: the message, that, and his answer, a reaction and the rest.
let worded: [(String, String, (String, String))] = [
    ("how much did that castle cost you", "A lord does not read out his books.", ("More than you would guess.", "But I do not read out my books to everybody.")),
    ("are you going to hide in there all day??", "When it suits me. Man your walls.", ("Not all day, no.", "I come when it suits me, so put somebody on your walls.")),
    ("haha your farms are gone", "You cost me 2 buildings, I cost you 5 buildings.", ("Two of them, yes.", "You cost me 2 buildings and I cost you 5. Keep laughing.")),
    ("help i dont know what to build", "Dig a well before you need one.", ("Start with a well.", "You only miss it when it burns, and then it is late.")),
    ("please dont hurt me", "Fields without guards are an invitation.", ("Then help me resist.", "Put guards on your fields. Without them they invite me.")),
    ("i am the best player here", "I have seen larger hunting parties.", ("The best of how many?", "I have seen hunting parties larger than your army.")),
    ("did your army get lost", "At home, behind my walls. Come and count them.", ("Lost? No.", "They sit at home behind my walls. Come over and count them.")),
]

/// The player's line, then what David calls him and what is on his mind (call, name, mind), the talk so far (say, who, what)
/// and one line per thing it can mean: key, description, what David has to say about it ("=": nothing from here, the game has the
/// answer; empty: whatever he likes). First say which it is, then write the answer, twice over. The model mixes up who
/// did what, so the game checks every line again and takes the first that will do (david_chat.rs `fit`).
@available(macOS 26, *)
func chat(_ input: String) async throws {
    let lines = input.split(separator: "\n").map(String.init)
    let rows = lines.dropFirst().map { $0.split(separator: "\t", omittingEmptySubsequences: false).map(String.init) }.filter { $0.count == 3 }
    let (talk, kinds) = (rows.filter { $0[0] == "say" }, rows.filter { $0[0] != "say" && $0[0] != "call" })
    guard let text = lines.first, !kinds.isEmpty, modelStatus() == .ready else { return }
    let model = SystemLanguageModel(guardrails: .permissiveContentTransformations)
    var key = kinds[0][0]
    if kinds.count > 1 {
        let root = DynamicGenerationSchema(name: "Meaning", properties: [.init(name: "kind", schema: DynamicGenerationSchema(name: "Kind", anyOf: kinds.map { $0[0] }))])
        let sorter = LanguageModelSession(model: model, instructions: "A player of a castle game writes to Lord David. Say what the message is:\n"
            + kinds.map { "\($0[0]): the player \($0[1])" }.joined(separator: "\n"))
        let meaning = try await sorter.respond(to: "Message: \"\(text)\"", schema: try GenerationSchema(root: root, dependencies: []), options: GenerationOptions(sampling: .greedy))
        key = try meaning.content.value(String.self, forProperty: "kind")
    }
    guard let brief = kinds.first(where: { $0[0] == key })?[2] else { return }
    let call = rows.first { $0[0] == "call" }
    let (name, mind) = (call?[1] ?? "Kleiner", call?[2] ?? "")
    func words(_ s: String) -> Transcript.Segment { .text(.init(content: s)) }
    let answer = try GenerationSchema(root: DynamicGenerationSchema(name: "Answer", properties: [
        .init(name: "reaction", schema: DynamicGenerationSchema(type: String.self)), .init(name: "rest", schema: DynamicGenerationSchema(type: String.self))]), dependencies: [])
    var said: [String] = []
    for _ in 0..<(brief == "=" ? 0 : 2) {
        var talked: [Transcript.Entry] = []
        var prompt = text
        if brief.isEmpty {
            talked.append(.instructions(.init(segments: [words("""
                You are Lord David von Lindschied, chatting with the player of a castle game, who is his \(name == "Freund" ? "ally" : "rival"). You have your own castle. You come from the Rhineland, \
                are a second son without an inheritance, came east with Barbarossa and stayed. You are not married.\(mind.isEmpty ? "" : " Right now you think: \"\(mind)\" Mention it if it fits.")

                You are witty, calm and a little arrogant, and you talk like a normal person of today who types in a chat. Answer what the player just wrote, directly and concretely, in one or two \
                short sentences of plain English. If it is a question, answer it first. You can have opinions about anything, also about things from today. You may ask something back. \
                "\(name)" is what you call the player, at most in every fourth answer.

                No comparisons with "like", no riddles, no nature images, no old-fashioned words. Do not say how the match is going: no numbers of soldiers, no attacks, no losses, no offers of peace.
                """)], toolDefinitions: [])))
            var before = manner.shuffled().prefix(7).map { ($0.0, $0.1) }
            // the last two exchanges; what he said unasked answers nothing
            var asked = "(says nothing)"
            for row in talk.suffix(5) { if row[1] == "David" { before.append((asked, row[2])); asked = "(says nothing)" } else { asked = row[2] } }
            for (you, he) in before { talked += [.prompt(.init(segments: [words(you)])), .response(.init(assetIDs: [], segments: [words(he)]))] }
        } else {
            talked.append(.instructions(.init(segments: [words("""
                You put the chat lines of Lord David into words, a calm, dry-witted lord in a castle game. He writes to the player, whom he sometimes calls \(name). "I" is always David, "you" is always the player.

                You get a message from the player and what David has to say. His answer has two parts. First a reaction of two to eight words to exactly what the player wrote: a yes or no if it is a question, \
                a dry remark, or one of the player's words thrown back. It claims nothing about the match. Then what he has to say, reworded so that it follows on: every number stays, and who did what to whom. \
                No comparisons, no poetry, no exclamation marks.
                """)], toolDefinitions: [])))
            for (you, brief, he) in worded.shuffled().prefix(4) {
                talked += [.prompt(.init(segments: [words("Message: \(you)\nDavid has to say: \(brief)")])), .response(.init(assetIDs: [], segments: [words("{\"reaction\": \"\(he.0)\", \"rest\": \"\(he.1)\"}")]))]
            }
            prompt = "Message: \(text)\nDavid has to say: \(brief)"
        }
        let writer = LanguageModelSession(model: model, transcript: Transcript(entries: talked))
        let options = GenerationOptions(temperature: 0.7, maximumResponseTokens: 80)
        var reply: String?
        if brief.isEmpty { reply = try? await writer.respond(to: prompt, options: options).content }
        else if let parts = try? await writer.respond(to: prompt, schema: answer, options: options).content,
                let first = try? parts.value(String.self, forProperty: "reaction"), let rest = try? parts.value(String.self, forProperty: "rest") { reply = "\(first) \(rest)" }
        // the second paragraph is where it gets poetic; no half sentences and none of the examples
        guard let line = reply?.split(separator: "\n").first.map({ $0.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "\t", with: " ") }),
              let end = line.last, ".!?\"”".contains(end), !manner.contains(where: { line.hasPrefix($0.1.prefix(16)) }) else { continue }
        said.append(line)
    }
    print(([key] + said).joined(separator: "\t"))
}

if CommandLine.arguments.dropFirst().elementsEqual(["--chat"]), #available(macOS 26, *) {
    try? await chat(String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self))
} else if CommandLine.arguments.dropFirst().elementsEqual(["--availability"]) {
    print(modelStatus().rawValue)
} else if #available(macOS 26, *) {
    try? await respond(Array(CommandLine.arguments.dropFirst()))
}
