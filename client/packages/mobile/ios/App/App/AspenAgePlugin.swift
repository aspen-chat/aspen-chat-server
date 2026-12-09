import Capacitor
import DeclaredAgeRange
import UIKit

/// What the device says of its user's age (`AspenAge` in the app's `src/api/ageGate.ts`, which
/// Android's plugin of the same name answers too), through Declared Age Range. Nothing is kept:
/// the app asks each time it starts.
@objc(AspenAgePlugin)
public class AspenAgePlugin: CAPPlugin, CAPBridgedPlugin {
    public let identifier = "AspenAgePlugin"
    public let jsName = "AspenAge"
    public let pluginMethods: [CAPPluginMethod] = [
        CAPPluginMethod(name: "check", returnType: CAPPluginReturnPromise),
    ]

    /// The youngest age that may use Aspen.
    static let adult = 18

    /// What the system said: the values of `signal` in `check`'s answer.
    enum Signal: String {
        case adult
        case minor
        case none
    }

    /// Answers `{ signal }`.
    @objc func check(_ call: CAPPluginCall) {
        Task { @MainActor in
            let signal = await Self.signal(in: self.bridge?.viewController)
            call.resolve(["signal": signal.rawValue])
        }
    }

    /// The launch argument a simulator answers from (`-AspenAgeCheck minor`, `adult`, or
    /// `none`), in place of Declared Age Range, which Apple supports only on devices and which
    /// leaves the app waiting there. Without it a simulator answers `adult`, so tests of
    /// anything else start at the app. Devices never read it.
    static let simulatorAnswerKey = "AspenAgeCheck"

    /// What the system says of the user's age, asked wherever the user is: the system's sheet
    /// asks them to share an age range with one gate, `adult`. A range whose lower bound is below
    /// it, or that has none (the range below the gate), is `minor`. A system too old to ask, a
    /// user who declines to share, or any failure is `none`.
    @MainActor
    static func signal(in viewController: UIViewController?) async -> Signal {
        #if targetEnvironment(simulator)
        let answer = UserDefaults.standard.string(forKey: simulatorAnswerKey)
        return answer.flatMap(Signal.init(rawValue:)) ?? .adult
        #else
        guard #available(iOS 26.0, *), let viewController else {
            return .none
        }
        do {
            let response = try await AgeRangeService.shared.requestAgeRange(
                ageGates: adult,
                in: viewController
            )
            switch response {
            case .declinedSharing:
                return .none
            case let .sharing(range):
                guard let lower = range.lowerBound, lower >= adult else {
                    return .minor
                }
                return .adult
            // A kind of answer a later system adds says nothing this build can read.
            @unknown default:
                return .none
            }
        } catch {
            return .none
        }
        #endif
    }
}
